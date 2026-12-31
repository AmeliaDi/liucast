use std::time::{SystemTime, UNIX_EPOCH};

use super::der::{integer_u64, positive_integer, single_element, Element, Reader};
use super::p256::verify_p256_sha256;
use super::rsa::RsaPublicKey;

const OID_RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_RSA_PKCS1_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a];
const OID_MGF1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x08];
const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SERVER_AUTH: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];
const OID_EXTENDED_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x25];
const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1d, 0x11];

#[derive(Clone, Copy)]
pub(crate) enum PublicKey<'a> {
    Rsa { modulus: &'a [u8], exponent: u32 },
    P256(&'a [u8]),
}

impl<'a> PublicKey<'a> {
    fn verify(self, algorithm: SignatureAlgorithm, message: &[u8], signature: &[u8]) -> bool {
        match (self, algorithm) {
            (Self::Rsa { modulus, exponent }, SignatureAlgorithm::RsaPkcs1Sha256) => RsaPublicKey {
                modulus: modulus.to_vec(),
                exponent,
            }
            .verify_pkcs1_sha256(message, signature),
            (Self::Rsa { modulus, exponent }, SignatureAlgorithm::RsaPssSha256) => RsaPublicKey {
                modulus: modulus.to_vec(),
                exponent,
            }
            .verify_pss_sha256(message, signature),
            (Self::P256(key), SignatureAlgorithm::EcdsaP256Sha256) => {
                verify_p256_sha256(message, key, signature)
            }
            _ => false,
        }
    }

    pub(crate) fn verify_certificate_verify(
        self,
        algorithm: u16,
        message: &[u8],
        signature: &[u8],
    ) -> bool {
        match (self, algorithm) {
            (Self::P256(key), 0x0403) => verify_p256_sha256(message, key, signature),
            (Self::Rsa { modulus, exponent }, 0x0804) => RsaPublicKey {
                modulus: modulus.to_vec(),
                exponent,
            }
            .verify_pss_sha256(message, signature),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SignatureAlgorithm {
    RsaPkcs1Sha256,
    RsaPssSha256,
    EcdsaP256Sha256,
    Unsupported,
}

#[derive(Default)]
struct Extensions<'a> {
    basic_constraints: Option<(bool, Option<u64>)>,
    key_usage: Option<&'a [u8]>,
    extended_key_usage: Option<bool>,
    subject_alt_name: Option<Vec<(u8, &'a [u8])>>,
}

struct Certificate<'a> {
    der: &'a [u8],
    tbs: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    not_before: i64,
    not_after: i64,
    public_key: PublicKey<'a>,
    signature_algorithm: SignatureAlgorithm,
    signature: &'a [u8],
    extensions: Extensions<'a>,
}

pub(crate) fn validate_server_certificate<'a>(
    chain: &[&'a [u8]],
    root_der: &[Vec<u8>],
    hostname: &str,
) -> Result<PublicKey<'a>, String> {
    if chain.is_empty() || chain.len() > 8 {
        return Err("certificate chain must contain one to eight certificates".into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock is before the Unix epoch".to_string())?
        .as_secs() as i64;
    let certificates = chain
        .iter()
        .map(|der| parse_certificate(der))
        .collect::<Result<Vec<_>, _>>()?;
    // Unsupported or malformed system roots are never used as trust anchors,
    // but an unrelated root must not make every other system root unusable.
    let roots = root_der
        .iter()
        .filter_map(|der| parse_certificate(der).ok())
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return Err("no supported system trust roots could be parsed".into());
    }
    let leaf = &certificates[0];
    let server_public_key = leaf.public_key;
    check_validity(leaf, now)?;
    if leaf.extensions.basic_constraints.is_some_and(|(ca, _)| ca) {
        return Err("server certificate is a CA certificate".into());
    }
    if let Some(usage) = leaf.extensions.key_usage {
        if usage.first().is_some_and(|bits| bits & 0x80 == 0) {
            return Err("server key usage does not allow digital signatures".into());
        }
    }
    if leaf.extensions.extended_key_usage == Some(false) {
        return Err("server certificate lacks the TLS server authentication EKU".into());
    }
    verify_hostname(leaf, hostname)?;

    let mut index = 0_usize;
    loop {
        let current = &certificates[index];
        check_validity(current, now)?;
        if roots.iter().any(|root| root.der == current.der) {
            return Ok(server_public_key);
        }
        let root_parent = roots
            .iter()
            .find(|candidate| candidate.subject == current.issuer);
        // A server can supply a cross-signed certificate even when a trusted
        // same-name root verifies this certificate directly. If that root has
        // a different key, fall through and try the supplied chain instead.
        if let Some(parent) = root_parent {
            if verify_issuer(current, parent, index, now).is_ok() {
                return Ok(server_public_key);
            }
        }
        let chain_parent = certificates.get(index + 1).filter(|candidate| {
            candidate.subject == current.issuer && candidate.der != current.der
        });
        let (parent, trusted, next_index) = if let Some(parent) = chain_parent {
            let trusted = roots.iter().any(|root| root.der == parent.der);
            (parent, trusted, Some(index + 1))
        } else if let Some(parent) = root_parent {
            (parent, true, None)
        } else {
            return Err("certificate path does not terminate at a system trust root".into());
        };
        verify_issuer(current, parent, index, now)?;
        if trusted {
            return Ok(server_public_key);
        }
        index = next_index.ok_or_else(|| "invalid certificate path state".to_string())?;
        if index >= certificates.len() {
            return Err("incomplete certificate path".into());
        }
    }
}

fn verify_issuer(
    current: &Certificate<'_>,
    parent: &Certificate<'_>,
    index: usize,
    now: i64,
) -> Result<(), String> {
    check_validity(parent, now)?;
    match parent.extensions.basic_constraints {
        Some((true, path_length)) => {
            if path_length.is_some_and(|limit| index as u64 > limit) {
                return Err("certificate path exceeds the CA path length constraint".into());
            }
        }
        _ => return Err("certificate issuer is not a CA".into()),
    }
    if let Some(usage) = parent.extensions.key_usage {
        if usage.first().is_some_and(|bits| bits & 0x04 == 0) {
            return Err("certificate issuer key usage does not allow certificate signing".into());
        }
    }
    if !parent
        .public_key
        .verify(current.signature_algorithm, current.tbs, current.signature)
    {
        return Err("certificate signature verification failed".into());
    }
    Ok(())
}

fn parse_certificate(der: &[u8]) -> Result<Certificate<'_>, String> {
    if der.len() > 65_536 {
        return Err("certificate exceeds the 64 KiB limit".into());
    }
    let certificate = single_element(der, 0x30)?;
    let mut outer = Reader::new(certificate.content);
    let tbs_element = outer.read(0x30)?;
    let outer_algorithm = outer.read(0x30)?;
    let signature = zero_bit_string(outer.read(3)?)?;
    outer.finish()?;

    let mut tbs = Reader::new(tbs_element.content);
    let version = single_element(tbs.read(0xa0)?.content, 2)?;
    if integer_u64(version)? != 2 {
        return Err("only X.509 v3 certificates are supported".into());
    }
    let serial = positive_integer(tbs.read(2)?)?;
    if serial.len() > 21 {
        return Err("certificate serial number exceeds 20 octets".into());
    }
    let inner_algorithm = tbs.read(0x30)?;
    if inner_algorithm.raw != outer_algorithm.raw {
        return Err("inner and outer certificate signature algorithms differ".into());
    }
    let signature_algorithm = parse_signature_algorithm(outer_algorithm)?;
    let issuer = tbs.read(0x30)?.raw;
    let validity = tbs.read(0x30)?;
    let (not_before, not_after) = parse_validity(validity)?;
    let subject = tbs.read(0x30)?.raw;
    let public_key = parse_public_key(tbs.read(0x30)?)?;
    let extensions = if tbs.is_empty() {
        Extensions::default()
    } else {
        let extension_wrapper = tbs.read(0xa3)?;
        if !tbs.is_empty() {
            return Err("unsupported or duplicate certificate fields after extensions".into());
        }
        parse_extensions(single_element(extension_wrapper.content, 0x30)?)?
    };
    Ok(Certificate {
        der,
        tbs: tbs_element.raw,
        issuer,
        subject,
        not_before,
        not_after,
        public_key,
        signature_algorithm,
        signature,
        extensions,
    })
}

fn check_validity(certificate: &Certificate<'_>, now: i64) -> Result<(), String> {
    if now < certificate.not_before || now > certificate.not_after {
        return Err("certificate is not valid at the current system time".into());
    }
    Ok(())
}

fn parse_validity(element: Element<'_>) -> Result<(i64, i64), String> {
    let mut reader = Reader::new(element.content);
    let not_before = parse_time(reader.read_any()?)?;
    let not_after = parse_time(reader.read_any()?)?;
    reader.finish()?;
    if not_after < not_before {
        return Err("certificate validity interval is inverted".into());
    }
    Ok((not_before, not_after))
}

fn parse_time(element: Element<'_>) -> Result<i64, String> {
    let text =
        std::str::from_utf8(element.content).map_err(|_| "invalid certificate time".to_string())?;
    let (year, offset) = match element.tag {
        0x17 if text.len() == 13 => {
            let short_year = decimal(&text.as_bytes()[0..2])? as i64;
            (
                if short_year >= 50 {
                    1900 + short_year
                } else {
                    2000 + short_year
                },
                2,
            )
        }
        0x18 if text.len() == 15 => (decimal(&text.as_bytes()[0..4])? as i64, 4),
        _ => return Err("certificate time must be canonical UTCTime or GeneralizedTime".into()),
    };
    if !text.ends_with('Z') {
        return Err("certificate time must use UTC".into());
    }
    let month = decimal(&text.as_bytes()[offset..offset + 2])? as i64;
    let day = decimal(&text.as_bytes()[offset + 2..offset + 4])? as i64;
    let hour = decimal(&text.as_bytes()[offset + 4..offset + 6])? as i64;
    let minute = decimal(&text.as_bytes()[offset + 6..offset + 8])? as i64;
    let second = decimal(&text.as_bytes()[offset + 8..offset + 10])? as i64;
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err("certificate contains an invalid calendar time".into());
    }
    let days = days_from_civil(year, month, day);
    days.checked_mul(86_400)
        .and_then(|value| value.checked_add(hour * 3600 + minute * 60 + second))
        .ok_or_else(|| "certificate time overflow".to_string())
}

fn decimal(bytes: &[u8]) -> Result<u32, String> {
    let mut value = 0_u32;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return Err("certificate time contains a non-digit".into());
        }
        value = value * 10 + u32::from(byte - b'0');
    }
    Ok(value)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(mut year: i64, month: i64, day: i64) -> i64 {
    year -= i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let adjusted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn parse_signature_algorithm(element: Element<'_>) -> Result<SignatureAlgorithm, String> {
    let mut reader = Reader::new(element.content);
    let oid = reader.read(6)?.content;
    let result = if oid == OID_RSA_PKCS1_SHA256 {
        if !reader.is_empty() {
            reader.read(5)?;
        }
        SignatureAlgorithm::RsaPkcs1Sha256
    } else if oid == OID_ECDSA_SHA256 {
        if !reader.is_empty() {
            return Err("ECDSA signature algorithm has unexpected parameters".into());
        }
        SignatureAlgorithm::EcdsaP256Sha256
    } else if oid == OID_RSA_PSS {
        parse_pss_parameters(reader.read(0x30)?)?;
        SignatureAlgorithm::RsaPssSha256
    } else {
        // A trust anchor's own signature is not part of path verification. Keep
        // such an anchor parseable, but any attempt to rely on this algorithm
        // for a non-anchor certificate fails in PublicKey::verify.
        return Ok(SignatureAlgorithm::Unsupported);
    };
    reader.finish()?;
    Ok(result)
}

fn parse_pss_parameters(element: Element<'_>) -> Result<(), String> {
    let mut reader = Reader::new(element.content);
    let hash = reader.read(0xa0)?;
    check_sha256_algorithm(single_element(hash.content, 0x30)?)?;
    let mgf = single_element(reader.read(0xa1)?.content, 0x30)?;
    let mut mgf_reader = Reader::new(mgf.content);
    if mgf_reader.read(6)?.content != OID_MGF1 {
        return Err("RSA-PSS mask generation is not MGF1".into());
    }
    check_sha256_algorithm(mgf_reader.read(0x30)?)?;
    mgf_reader.finish()?;
    let salt = integer_u64(single_element(reader.read(0xa2)?.content, 2)?)?;
    if salt != 32 {
        return Err("RSA-PSS salt length must be 32".into());
    }
    if !reader.is_empty() {
        let trailer = integer_u64(single_element(reader.read(0xa3)?.content, 2)?)?;
        if trailer != 1 {
            return Err("unsupported RSA-PSS trailer".into());
        }
    }
    reader.finish()
}

fn check_sha256_algorithm(element: Element<'_>) -> Result<(), String> {
    let mut reader = Reader::new(element.content);
    if reader.read(6)?.content != OID_SHA256 {
        return Err("only SHA-256 is supported".into());
    }
    if !reader.is_empty() {
        let null = reader.read(5)?;
        if !null.content.is_empty() {
            return Err("invalid SHA-256 parameters".into());
        }
    }
    reader.finish()
}

fn parse_public_key(element: Element<'_>) -> Result<PublicKey<'_>, String> {
    let mut reader = Reader::new(element.content);
    let algorithm = reader.read(0x30)?;
    let key = zero_bit_string(reader.read(3)?)?;
    reader.finish()?;
    let mut algorithm_reader = Reader::new(algorithm.content);
    let oid = algorithm_reader.read(6)?.content;
    if oid == OID_RSA_ENCRYPTION {
        if !algorithm_reader.is_empty() {
            let null = algorithm_reader.read(5)?;
            if !null.content.is_empty() {
                return Err("invalid RSA key parameters".into());
            }
        }
        algorithm_reader.finish()?;
        let key_sequence = single_element(key, 0x30)?;
        let mut key_reader = Reader::new(key_sequence.content);
        let modulus = positive_integer(key_reader.read(2)?)?;
        let modulus = modulus.strip_prefix(&[0]).unwrap_or(modulus);
        let exponent = integer_u64(key_reader.read(2)?)?;
        let exponent =
            u32::try_from(exponent).map_err(|_| "RSA exponent is too large".to_string())?;
        key_reader.finish()?;
        if modulus.len() < 256 || modulus.len() > 512 || exponent < 3 || exponent & 1 == 0 {
            return Err("RSA public key parameters are outside supported limits".into());
        }
        Ok(PublicKey::Rsa { modulus, exponent })
    } else if oid == OID_EC_PUBLIC_KEY {
        if algorithm_reader.read(6)?.content != OID_P256 {
            return Err("only the P-256 elliptic curve is supported".into());
        }
        algorithm_reader.finish()?;
        if key.len() != 65 || key[0] != 4 {
            return Err("P-256 public key is not uncompressed".into());
        }
        Ok(PublicKey::P256(key))
    } else {
        Err("unsupported certificate public key algorithm".into())
    }
}

fn zero_bit_string(element: Element<'_>) -> Result<&[u8], String> {
    if element.content.first() != Some(&0) {
        return Err("signature and public-key BIT STRINGs must have zero unused bits".into());
    }
    Ok(&element.content[1..])
}

fn bit_string(element: Element<'_>) -> Result<&[u8], String> {
    let Some(&unused) = element.content.first() else {
        return Err("empty DER BIT STRING".into());
    };
    if unused > 7 {
        return Err("invalid DER BIT STRING unused-bit count".into());
    }
    let bits = &element.content[1..];
    if bits.is_empty() && unused != 0 {
        return Err("DER BIT STRING has unused bits but no content".into());
    }
    if unused != 0
        && bits
            .last()
            .is_some_and(|last| last & ((1_u8 << unused) - 1) != 0)
    {
        return Err("DER BIT STRING has nonzero unused bits".into());
    }
    Ok(bits)
}

fn parse_extensions(element: Element<'_>) -> Result<Extensions<'_>, String> {
    let mut reader = Reader::new(element.content);
    let mut result = Extensions::default();
    let mut seen = Vec::new();
    while !reader.is_empty() {
        let sequence = reader.read(0x30)?;
        let mut extension = Reader::new(sequence.content);
        let oid = extension.read(6)?.content;
        if seen.contains(&oid) {
            return Err("duplicate certificate extension".into());
        }
        seen.push(oid);
        let first_value = extension.read_any()?;
        let (critical, value) = if first_value.tag == 1 {
            if first_value.content.len() != 1
                || (first_value.content[0] != 0 && first_value.content[0] != 0xff)
            {
                return Err("invalid DER BOOLEAN".into());
            }
            (first_value.content[0] != 0, extension.read(4)?)
        } else if first_value.tag == 4 {
            (false, first_value)
        } else {
            return Err("certificate extension is missing its value".into());
        };
        extension.finish()?;
        match oid {
            OID_BASIC_CONSTRAINTS => {
                result.basic_constraints = Some(parse_basic_constraints(value.content)?);
            }
            OID_KEY_USAGE => {
                let bits = bit_string(single_element(value.content, 3)?)?;
                if bits.is_empty() {
                    return Err("empty key usage".into());
                }
                result.key_usage = Some(bits);
            }
            OID_EXTENDED_KEY_USAGE => {
                result.extended_key_usage = Some(parse_server_eku(value.content)?);
            }
            OID_SUBJECT_ALT_NAME => {
                result.subject_alt_name = Some(parse_subject_alt_name(value.content)?);
            }
            _ if critical => return Err("unsupported critical certificate extension".into()),
            _ => {}
        }
    }
    Ok(result)
}

fn parse_basic_constraints(data: &[u8]) -> Result<(bool, Option<u64>), String> {
    let sequence = single_element(data, 0x30)?;
    let mut reader = Reader::new(sequence.content);
    let mut ca = false;
    let mut path_length = None;
    if !reader.is_empty() {
        let first = reader.read_any()?;
        if first.tag == 1 {
            if first.content.len() != 1 || (first.content[0] != 0 && first.content[0] != 0xff) {
                return Err("invalid BasicConstraints BOOLEAN".into());
            }
            ca = first.content[0] != 0;
            if !reader.is_empty() {
                path_length = Some(integer_u64(reader.read(2)?)?);
            }
        } else if first.tag == 2 {
            path_length = Some(integer_u64(first)?);
        } else {
            return Err("invalid BasicConstraints".into());
        }
    }
    reader.finish()?;
    if !ca && path_length.is_some() {
        return Err("path length is present without CA BasicConstraints".into());
    }
    Ok((ca, path_length))
}

fn parse_server_eku(data: &[u8]) -> Result<bool, String> {
    let sequence = single_element(data, 0x30)?;
    let mut reader = Reader::new(sequence.content);
    let mut server_auth = false;
    while !reader.is_empty() {
        server_auth |= reader.read(6)?.content == OID_SERVER_AUTH;
    }
    Ok(server_auth)
}

fn parse_subject_alt_name(data: &[u8]) -> Result<Vec<(u8, &[u8])>, String> {
    let sequence = single_element(data, 0x30)?;
    let mut reader = Reader::new(sequence.content);
    let mut names = Vec::new();
    while !reader.is_empty() {
        let name = reader.read_any()?;
        if name.tag == 0x82 || name.tag == 0x87 {
            names.push((name.tag, name.content));
        }
    }
    if names.is_empty() {
        return Err("subjectAltName has no supported DNS or IP names".into());
    }
    Ok(names)
}

fn verify_hostname(certificate: &Certificate<'_>, hostname: &str) -> Result<(), String> {
    let hostname = hostname.strip_suffix('.').unwrap_or(hostname);
    if hostname.is_empty() || !hostname.is_ascii() {
        return Err("hostname must be non-empty ASCII; IDNA conversion is unsupported".into());
    }
    let names = certificate
        .extensions
        .subject_alt_name
        .as_ref()
        .ok_or_else(|| "server certificate has no subjectAltName".to_string())?;
    if let Ok(address) = hostname.parse::<std::net::IpAddr>() {
        let expected = match address {
            std::net::IpAddr::V4(address) => address.octets().to_vec(),
            std::net::IpAddr::V6(address) => address.octets().to_vec(),
        };
        if names
            .iter()
            .any(|(tag, value)| *tag == 0x87 && *value == expected)
        {
            return Ok(());
        }
        return Err("certificate IP subjectAltName does not match".into());
    }
    if !valid_dns_name(hostname) {
        return Err("invalid DNS hostname".into());
    }
    for (tag, pattern) in names {
        if *tag != 0x82 {
            continue;
        }
        let Ok(pattern) = std::str::from_utf8(pattern) else {
            continue;
        };
        if dns_name_matches(pattern, hostname) {
            return Ok(());
        }
    }
    Err("certificate DNS subjectAltName does not match the hostname".into())
}

fn valid_dns_name(hostname: &str) -> bool {
    hostname.len() <= 253
        && hostname.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

fn dns_name_matches(pattern: &str, hostname: &str) -> bool {
    if !pattern.is_ascii() || pattern.is_empty() || pattern.contains('\0') {
        return false;
    }
    let pattern = pattern.to_ascii_lowercase();
    let hostname = hostname.to_ascii_lowercase();
    if let Some(suffix) = pattern.strip_prefix("*.") {
        if suffix.contains('*')
            || suffix.split('.').count() < 2
            || !valid_dns_name(suffix)
            || !valid_dns_name(&hostname)
        {
            return false;
        }
        let mut host_labels = hostname.split('.');
        let left = host_labels.next().unwrap_or_default();
        !left.is_empty() && host_labels.collect::<Vec<_>>().join(".") == suffix
    } else {
        !pattern.contains('*') && valid_dns_name(&pattern) && pattern == hostname
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::p256::{p256_public_key_for_test, sign_p256_sha256_for_test};
    use super::*;

    struct CertSpec<'a> {
        public_key: &'a [u8; 65],
        signing_key: &'a [u8; 32],
        nonce: &'a [u8; 32],
        ca: bool,
        path_length: Option<u8>,
        dns_name: Option<&'a str>,
        eku_oid: Option<&'a [u8]>,
        not_before: &'a str,
        not_after: &'a str,
    }

    impl<'a> CertSpec<'a> {
        fn new(public_key: &'a [u8; 65], signing_key: &'a [u8; 32], nonce: &'a [u8; 32]) -> Self {
            Self {
                public_key,
                signing_key,
                nonce,
                ca: false,
                path_length: None,
                dns_name: Some("example.com"),
                eku_oid: Some(OID_SERVER_AUTH),
                not_before: "20000101000000Z",
                not_after: "99991231235959Z",
            }
        }
    }

    fn element(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut output = vec![tag];
        if content.len() < 128 {
            output.push(content.len() as u8);
        } else if content.len() <= 255 {
            output.extend_from_slice(&[0x81, content.len() as u8]);
        } else {
            output.push(0x82);
            output.extend_from_slice(&(content.len() as u16).to_be_bytes());
        }
        output.extend_from_slice(content);
        output
    }

    fn sequence(elements: &[Vec<u8>]) -> Vec<u8> {
        element(0x30, &elements.concat())
    }

    fn positive_der_integer(bytes: &[u8]) -> Vec<u8> {
        let mut bytes = bytes;
        while bytes.len() > 1 && bytes[0] == 0 && bytes[1] & 0x80 == 0 {
            bytes = &bytes[1..];
        }
        let padded;
        let bytes = if bytes[0] & 0x80 != 0 {
            padded = [vec![0], bytes.to_vec()].concat();
            &padded
        } else {
            bytes
        };
        element(2, bytes)
    }

    fn signature_algorithm() -> Vec<u8> {
        sequence(&[element(6, OID_ECDSA_SHA256)])
    }

    fn extension(oid: &[u8], value: Vec<u8>) -> Vec<u8> {
        sequence(&[element(6, oid), element(1, &[0xff]), element(4, &value)])
    }

    fn certificate(spec: CertSpec<'_>) -> Vec<u8> {
        let public_key_algorithm = sequence(&[element(6, OID_EC_PUBLIC_KEY), element(6, OID_P256)]);
        let mut public_key_bits = vec![0];
        public_key_bits.extend_from_slice(spec.public_key);
        let subject_public_key = sequence(&[public_key_algorithm, element(3, &public_key_bits)]);
        let validity = sequence(&[
            element(0x18, spec.not_before.as_bytes()),
            element(0x18, spec.not_after.as_bytes()),
        ]);
        let mut constraints = Vec::new();
        if spec.ca {
            constraints.push(element(1, &[0xff]));
        }
        if let Some(limit) = spec.path_length {
            constraints.push(element(2, &[limit]));
        }
        let mut extensions = vec![extension(OID_BASIC_CONSTRAINTS, sequence(&constraints))];
        let usage = if spec.ca { 0x04 } else { 0x80 };
        extensions.push(extension(OID_KEY_USAGE, element(3, &[0, usage])));
        if let Some(oid) = spec.eku_oid {
            extensions.push(extension(
                OID_EXTENDED_KEY_USAGE,
                sequence(&[element(6, oid)]),
            ));
        }
        if let Some(hostname) = spec.dns_name {
            extensions.push(extension(
                OID_SUBJECT_ALT_NAME,
                sequence(&[element(0x82, hostname.as_bytes())]),
            ));
        }
        let extensions = element(0xa3, &sequence(&extensions));
        let tbs = sequence(&[
            element(0xa0, &element(2, &[2])),
            element(2, &[1]),
            signature_algorithm(),
            sequence(&[]),
            validity,
            sequence(&[]),
            subject_public_key,
            extensions,
        ]);
        let signature = sign_der_for_test(&tbs, spec.signing_key, spec.nonce);
        let mut signature_bits = vec![0];
        signature_bits.extend_from_slice(&signature);
        sequence(&[tbs, signature_algorithm(), element(3, &signature_bits)])
    }

    pub(crate) fn sign_der_for_test(message: &[u8], key: &[u8; 32], nonce: &[u8; 32]) -> Vec<u8> {
        let raw = sign_p256_sha256_for_test(message, key, nonce);
        sequence(&[
            positive_der_integer(&raw[..32]),
            positive_der_integer(&raw[32..]),
        ])
    }

    pub(crate) struct LoopbackIdentity {
        pub(crate) chain: Vec<Vec<u8>>,
        pub(crate) root: Vec<u8>,
        pub(crate) signing_key: [u8; 32],
    }

    pub(crate) fn loopback_identity(root_byte: u8) -> LoopbackIdentity {
        let root_key = [root_byte; 32];
        let signing_key = [33; 32];
        let root_public = p256_public_key_for_test(&root_key);
        let leaf_public = p256_public_key_for_test(&signing_key);
        let mut root_spec = CertSpec::new(&root_public, &root_key, &[101; 32]);
        root_spec.ca = true;
        root_spec.path_length = Some(0);
        root_spec.dns_name = None;
        root_spec.eku_oid = None;
        let root = certificate(root_spec);
        let mut leaf_spec = CertSpec::new(&leaf_public, &root_key, &[103; 32]);
        leaf_spec.dns_name = Some("localhost");
        let leaf = certificate(leaf_spec);
        LoopbackIdentity {
            chain: vec![leaf, root.clone()],
            root,
            signing_key,
        }
    }

    fn test_path() -> (Vec<u8>, Vec<u8>, Vec<u8>, [u8; 65]) {
        let root_private = [11_u8; 32];
        let intermediate_private = [22_u8; 32];
        let leaf_private = [33_u8; 32];
        let root_public = p256_public_key_for_test(&root_private);
        let intermediate_public = p256_public_key_for_test(&intermediate_private);
        let leaf_public = p256_public_key_for_test(&leaf_private);
        let mut root_spec = CertSpec::new(&root_public, &root_private, &[101_u8; 32]);
        root_spec.ca = true;
        root_spec.path_length = Some(1);
        root_spec.dns_name = None;
        root_spec.eku_oid = None;
        let root = certificate(root_spec);
        let mut intermediate_spec =
            CertSpec::new(&intermediate_public, &root_private, &[102_u8; 32]);
        intermediate_spec.ca = true;
        intermediate_spec.path_length = Some(0);
        intermediate_spec.dns_name = None;
        intermediate_spec.eku_oid = None;
        let intermediate = certificate(intermediate_spec);
        let leaf = certificate(CertSpec::new(
            &leaf_public,
            &intermediate_private,
            &[103_u8; 32],
        ));
        (root, intermediate, leaf, leaf_public)
    }

    #[test]
    fn hostname_matching_is_san_style_and_rejects_partial_wildcards() {
        assert!(dns_name_matches("example.com", "example.com"));
        assert!(dns_name_matches("EXAMPLE.COM", "example.com"));
        assert!(dns_name_matches("*.example.com", "www.example.com"));
        assert!(!dns_name_matches("*.example.com", "example.com"));
        assert!(!dns_name_matches("*.example.com", "a.b.example.com"));
        assert!(!dns_name_matches("w*.example.com", "www.example.com"));
        assert!(!dns_name_matches("www.*.com", "www.example.com"));
        assert!(!dns_name_matches("*.com", "example.com"));
        assert!(!dns_name_matches("example.com.", "example.com"));
        assert!(!dns_name_matches("example.com", "example.com.evil.test"));
        assert!(!valid_dns_name("bad..host"));
        assert!(!valid_dns_name("-bad.example"));
    }

    #[test]
    fn calendar_conversion_and_invalid_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        let utc = Element {
            tag: 0x17,
            content: b"700101000000Z",
            raw: &[],
        };
        assert_eq!(parse_time(utc).unwrap(), 0);
        let invalid = Element {
            tag: 0x18,
            content: b"20250230000000Z",
            raw: &[],
        };
        assert!(parse_time(invalid).is_err());
    }

    #[test]
    fn valid_path_returns_leaf_key_and_rejects_hostname_or_signature_changes() {
        let (root, intermediate, leaf, leaf_public) = test_path();
        let chain = [leaf.as_slice(), intermediate.as_slice()];
        let public_key =
            validate_server_certificate(&chain, std::slice::from_ref(&root), "example.com")
                .expect("test-only explicitly trusted ECDSA path");
        assert!(matches!(
            public_key,
            PublicKey::P256(key) if key == leaf_public
        ));
        assert!(
            validate_server_certificate(&chain, std::slice::from_ref(&root), "other.example")
                .is_err()
        );
        let mut tampered = leaf.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(
            validate_server_certificate(&[&tampered, &intermediate], &[root], "example.com")
                .is_err()
        );
    }

    #[test]
    fn untrusted_expired_and_wrong_purpose_certificates_fail() {
        let (root, intermediate, leaf, leaf_public) = test_path();
        let other_private = [44_u8; 32];
        let other_public = p256_public_key_for_test(&other_private);
        let mut other_spec = CertSpec::new(&other_public, &other_private, &[104_u8; 32]);
        other_spec.ca = true;
        other_spec.dns_name = None;
        other_spec.eku_oid = None;
        let other_root = certificate(other_spec);
        assert!(validate_server_certificate(
            &[&leaf, &intermediate],
            std::slice::from_ref(&other_root),
            "example.com"
        )
        .is_err());

        let self_signed = certificate(CertSpec::new(&leaf_public, &[33_u8; 32], &[105_u8; 32]));
        assert!(
            validate_server_certificate(&[&self_signed], &[other_root], "example.com").is_err()
        );

        let mut expired_spec = CertSpec::new(&leaf_public, &[22_u8; 32], &[106_u8; 32]);
        expired_spec.not_after = "20010101000000Z";
        let expired = certificate(expired_spec);
        assert!(validate_server_certificate(
            &[&expired, &intermediate],
            std::slice::from_ref(&root),
            "example.com"
        )
        .is_err());

        let mut wrong_eku = CertSpec::new(&leaf_public, &[22_u8; 32], &[107_u8; 32]);
        wrong_eku.eku_oid = Some(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x02]);
        let wrong_eku = certificate(wrong_eku);
        assert!(
            validate_server_certificate(&[&wrong_eku, &intermediate], &[root], "example.com")
                .is_err()
        );
    }

    #[test]
    fn issuer_constraints_and_path_length_are_enforced() {
        let (root, _, leaf, _) = test_path();
        let intermediate_private = [22_u8; 32];
        let intermediate_public = p256_public_key_for_test(&intermediate_private);
        let mut non_ca = CertSpec::new(&intermediate_public, &[11_u8; 32], &[108_u8; 32]);
        non_ca.dns_name = None;
        non_ca.eku_oid = None;
        let non_ca = certificate(non_ca);
        assert!(validate_server_certificate(
            &[&leaf, &non_ca],
            std::slice::from_ref(&root),
            "example.com"
        )
        .is_err());

        let root_private = [11_u8; 32];
        let root_public = p256_public_key_for_test(&root_private);
        let mut limited_root = CertSpec::new(&root_public, &root_private, &[109_u8; 32]);
        limited_root.ca = true;
        limited_root.path_length = Some(0);
        limited_root.dns_name = None;
        limited_root.eku_oid = None;
        let limited_root = certificate(limited_root);
        let mut intermediate = CertSpec::new(&intermediate_public, &root_private, &[110_u8; 32]);
        intermediate.ca = true;
        intermediate.path_length = Some(0);
        intermediate.dns_name = None;
        intermediate.eku_oid = None;
        let intermediate = certificate(intermediate);
        assert!(validate_server_certificate(
            &[&leaf, &intermediate],
            &[limited_root],
            "example.com"
        )
        .is_err());
    }

    #[test]
    fn malformed_certificate_and_empty_chain_fail() {
        assert!(validate_server_certificate(&[&[0x30, 0x80, 0, 0]], &[], "example.com").is_err());
        assert!(validate_server_certificate(&[], &[], "example.com").is_err());
    }
}
