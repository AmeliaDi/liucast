use std::sync::atomic::{AtomicBool, Ordering};

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state = [
        0x6a09e667_u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    let backend = sha256_backend();
    for chunk in padded.as_chunks::<64>().0 {
        match backend {
            ShaBackend::Portable => sha256_compress_portable(&mut state, chunk),
            ShaBackend::Hardware => {
                // SAFETY: sha256_backend checks SHA and all instruction-set prerequisites.
                unsafe { sha256_compress_hardware(&mut state, chunk) }
            }
        }
    }
    let mut output = [0_u8; 32];
    for (chunk, value) in output.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        chunk.copy_from_slice(&value.to_be_bytes());
    }
    output
}

#[derive(Clone, Copy)]
enum ShaBackend {
    Portable,
    Hardware,
}

fn sha256_backend() -> ShaBackend {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sha")
        && std::arch::is_x86_feature_detected!("ssse3")
        && std::arch::is_x86_feature_detected!("sse4.1")
    {
        log_backend_once(&LOGGED, "x86_64 sha+ssse3+sse4.1");
        return ShaBackend::Hardware;
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha2") {
        log_backend_once(&LOGGED, "aarch64 sha2");
        return ShaBackend::Hardware;
    }
    log_backend_once(&LOGGED, "portable");
    ShaBackend::Portable
}

fn log_backend_once(logged: &AtomicBool, backend: &str) {
    if !logged.swap(true, Ordering::Relaxed) {
        liucast_log::info!("net::tls::crypto", "sha256 backend={backend}");
    }
}

fn sha256_compress_portable(state: &mut [u32; 8], chunk: &[u8]) {
    let mut schedule = [0_u32; 64];
    for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
        schedule[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
    }
    for index in 16..64 {
        let s0 = schedule[index - 15].rotate_right(7)
            ^ schedule[index - 15].rotate_right(18)
            ^ (schedule[index - 15] >> 3);
        let s1 = schedule[index - 2].rotate_right(17)
            ^ schedule[index - 2].rotate_right(19)
            ^ (schedule[index - 2] >> 10);
        schedule[index] = schedule[index - 16]
            .wrapping_add(s0)
            .wrapping_add(schedule[index - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for index in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(choose)
            .wrapping_add(SHA256_K[index])
            .wrapping_add(schedule[index]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(value);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sha,ssse3,sse4.1")]
unsafe fn sha256_compress_hardware(state: &mut [u32; 8], chunk: &[u8]) {
    use std::arch::x86_64::*;
    unsafe {
        let dcba = _mm_loadu_si128(state.as_ptr().cast());
        let hgfe = _mm_loadu_si128(state.as_ptr().add(4).cast());
        let cdab = _mm_shuffle_epi32(dcba, 0xb1);
        let efgh = _mm_shuffle_epi32(hgfe, 0x1b);
        let mut abef = _mm_alignr_epi8(cdab, efgh, 8);
        let mut cdgh = _mm_blend_epi16(efgh, cdab, 0xf0);
        let abef_initial = abef;
        let cdgh_initial = cdgh;
        let byte_order = _mm_set_epi64x(0x0c0d_0e0f_0809_0a0b, 0x0405_0607_0001_0203);
        let mut words: [__m128i; 4] = core::array::from_fn(|index| {
            _mm_shuffle_epi8(
                _mm_loadu_si128(chunk.as_ptr().add(index * 16).cast()),
                byte_order,
            )
        });
        for base in (0..64).step_by(4) {
            let slot = (base / 4) % 4;
            if base >= 16 {
                let w0 = words[slot];
                let w1 = words[(slot + 1) % 4];
                let w2 = words[(slot + 2) % 4];
                let w3 = words[(slot + 3) % 4];
                let t1 = _mm_sha256msg1_epu32(w0, w1);
                let t2 = _mm_alignr_epi8(w3, w2, 4);
                words[slot] = _mm_sha256msg2_epu32(_mm_add_epi32(t1, t2), w3);
            }
            let constants = _mm_set_epi32(
                SHA256_K[base + 3] as i32,
                SHA256_K[base + 2] as i32,
                SHA256_K[base + 1] as i32,
                SHA256_K[base] as i32,
            );
            let t1 = _mm_add_epi32(words[slot], constants);
            cdgh = _mm_sha256rnds2_epu32(cdgh, abef, t1);
            let t2 = _mm_shuffle_epi32(t1, 0x0e);
            abef = _mm_sha256rnds2_epu32(abef, cdgh, t2);
        }
        abef = _mm_add_epi32(abef, abef_initial);
        cdgh = _mm_add_epi32(cdgh, cdgh_initial);
        let feba = _mm_shuffle_epi32(abef, 0x1b);
        let dchg = _mm_shuffle_epi32(cdgh, 0xb1);
        _mm_storeu_si128(state.as_mut_ptr().cast(), _mm_blend_epi16(feba, dchg, 0xf0));
        _mm_storeu_si128(
            state.as_mut_ptr().add(4).cast(),
            _mm_alignr_epi8(dchg, feba, 8),
        );
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "sha2")]
unsafe fn sha256_compress_hardware(state: &mut [u32; 8], chunk: &[u8]) {
    use std::arch::aarch64::*;
    unsafe {
        let mut abcd = vld1q_u32(state.as_ptr());
        let mut efgh = vld1q_u32(state.as_ptr().add(4));
        let abcd_initial = abcd;
        let efgh_initial = efgh;
        let mut words: [uint32x4_t; 4] = core::array::from_fn(|index| {
            let bytes = vld1q_u8(chunk.as_ptr().add(index * 16));
            #[cfg(target_endian = "little")]
            let bytes = vrev32q_u8(bytes);
            vreinterpretq_u32_u8(bytes)
        });
        for base in (0..64).step_by(4) {
            let slot = (base / 4) % 4;
            if base >= 16 {
                words[slot] = vsha256su1q_u32(
                    vsha256su0q_u32(words[slot], words[(slot + 1) % 4]),
                    words[(slot + 2) % 4],
                    words[(slot + 3) % 4],
                );
            }
            let scheduled = vaddq_u32(words[slot], vld1q_u32(SHA256_K[base..].as_ptr()));
            let previous = abcd;
            abcd = vsha256hq_u32(previous, efgh, scheduled);
            efgh = vsha256h2q_u32(efgh, previous, scheduled);
        }
        vst1q_u32(state.as_mut_ptr(), vaddq_u32(abcd, abcd_initial));
        vst1q_u32(state.as_mut_ptr().add(4), vaddq_u32(efgh, efgh_initial));
    }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
unsafe fn sha256_compress_hardware(state: &mut [u32; 8], chunk: &[u8]) {
    sha256_compress_portable(state, chunk);
}

pub(crate) fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut normalized = [0_u8; 64];
    if key.len() > normalized.len() {
        normalized[..32].copy_from_slice(&sha256(key));
    } else {
        normalized[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    let mut outer = Vec::with_capacity(96);
    for byte in normalized {
        inner.push(byte ^ 0x36);
        outer.push(byte ^ 0x5c);
    }
    inner.extend_from_slice(data);
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}

pub(crate) fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    hmac(salt, ikm)
}

pub(crate) fn hkdf_expand(
    secret: &[u8; 32],
    info: &[u8],
    length: usize,
) -> Result<Vec<u8>, String> {
    if length > 255 * 32 {
        return Err("HKDF output is too long".into());
    }
    let mut output = Vec::with_capacity(length);
    let mut previous = Vec::new();
    let mut counter = 1_u8;
    while output.len() < length {
        let mut input = Vec::with_capacity(previous.len() + info.len() + 1);
        input.extend_from_slice(&previous);
        input.extend_from_slice(info);
        input.push(counter);
        previous = hmac(secret, &input).to_vec();
        let take = (length - output.len()).min(32);
        output.extend_from_slice(&previous[..take]);
        counter = counter
            .checked_add(1)
            .ok_or_else(|| "HKDF counter overflow".to_string())?;
    }
    Ok(output)
}

pub(crate) fn hkdf_expand_label(
    secret: &[u8; 32],
    label: &str,
    context: &[u8],
    length: usize,
) -> Result<Vec<u8>, String> {
    let full_label = format!("tls13 {label}");
    if full_label.len() > u8::MAX as usize || context.len() > u8::MAX as usize {
        return Err("HKDF label is too long".into());
    }
    let mut info = Vec::new();
    info.extend_from_slice(&(length as u16).to_be_bytes());
    info.push(full_label.len() as u8);
    info.extend_from_slice(full_label.as_bytes());
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    hkdf_expand(secret, &info, length)
}

pub(crate) fn derive_secret(
    secret: &[u8; 32],
    label: &str,
    transcript: &[u8],
) -> Result<[u8; 32], String> {
    let bytes = hkdf_expand_label(secret, label, &sha256(transcript), 32)?;
    bytes
        .try_into()
        .map_err(|_| "internal HKDF length error".to_string())
}

pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (&a, &b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(text: &str) -> Vec<u8> {
        text.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let digit = |byte: u8| match byte {
                    b'0'..=b'9' => byte - b'0',
                    b'a'..=b'f' => byte - b'a' + 10,
                    b'A'..=b'F' => byte - b'A' + 10,
                    _ => panic!("invalid hex"),
                };
                digit(pair[0]) << 4 | digit(pair[1])
            })
            .collect()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    #[ignore]
    fn profile_tls_sha256() {
        let data = vec![0x5a; 16 * 1024];
        let start = std::time::Instant::now();
        let mut checksum = 0_u8;
        for _ in 0..256 {
            checksum ^= sha256(&data)[0];
        }
        let elapsed = start.elapsed();
        println!(
            "sha256: 256 x 16KiB blocks in {:?} ({:.2} MiB/s) checksum={checksum}",
            elapsed,
            256.0 * 16.0 / 1024.0 / elapsed.as_secs_f64()
        );
    }

    #[test]
    fn sha256_standard_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_hardware_matches_scalar_bit_for_bit() {
        if !matches!(sha256_backend(), ShaBackend::Hardware) {
            return;
        }
        for index in 0..128_u8 {
            let initial = std::array::from_fn(|i| {
                (i as u32)
                    .wrapping_mul(0x9e37_79b9)
                    .wrapping_add(u32::from(index))
            });
            let chunk: [u8; 64] = std::array::from_fn(|i| {
                (i as u8)
                    .wrapping_mul(37)
                    .wrapping_add(index.wrapping_mul(11))
            });
            let mut expected = initial;
            let mut actual = initial;
            sha256_compress_portable(&mut expected, &chunk);
            unsafe { sha256_compress_hardware(&mut actual, &chunk) };
            assert_eq!(actual, expected, "SHA-256 block {index}");
        }
    }

    #[test]
    fn hmac_rfc_4231_vector() {
        assert_eq!(
            hex(&hmac(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(&hmac(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn hkdf_rfc_5869_case_one() {
        let ikm = [0x0b; 22];
        let salt = decode_hex("000102030405060708090a0b0c");
        let info = decode_hex("f0f1f2f3f4f5f6f7f8f9");
        let prk = hkdf_extract(&salt, &ikm);
        assert_eq!(
            hex(&prk),
            "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"
        );
        assert_eq!(
            hex(&hkdf_expand(&prk, &info, 42).unwrap()),
            concat!(
                "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf",
                "34007208d5b887185865"
            )
        );
    }

    #[test]
    fn constant_time_comparison_rejects_tag_changes() {
        assert!(constant_time_eq(&[1, 2, 3], &[1, 2, 3]));
        assert!(!constant_time_eq(&[1, 2, 3], &[1, 2, 4]));
        assert!(!constant_time_eq(&[1, 2], &[1, 2, 0]));
    }
}
