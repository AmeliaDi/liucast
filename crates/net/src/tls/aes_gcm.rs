use std::sync::atomic::{AtomicBool, Ordering};

use super::crypto::constant_time_eq;

const SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

#[derive(Clone, Copy)]
enum CipherBackend {
    Portable,
    Aes,
    AesGhash,
}

#[derive(Clone)]
pub(crate) struct Aes128Gcm {
    round_keys: [u8; 176],
    h: [u8; 16],
    h_reversed: [u64; 2],
    backend: CipherBackend,
}

impl Aes128Gcm {
    pub(crate) fn new(key: &[u8; 16]) -> Self {
        let mut round_keys = [0_u8; 176];
        round_keys[..16].copy_from_slice(key);
        let mut generated = 16;
        let mut rcon = 0;
        let mut temporary = [0_u8; 4];
        while generated < round_keys.len() {
            temporary.copy_from_slice(&round_keys[generated - 4..generated]);
            if generated % 16 == 0 {
                temporary.rotate_left(1);
                for byte in &mut temporary {
                    *byte = SBOX[*byte as usize];
                }
                temporary[0] ^= RCON[rcon];
                rcon += 1;
            }
            for byte in temporary {
                round_keys[generated] = round_keys[generated - 16] ^ byte;
                generated += 1;
            }
        }
        let cipher = Self {
            round_keys,
            h: [0; 16],
            h_reversed: [0; 2],
            backend: CipherBackend::Portable,
        };
        let h = cipher.encrypt_block_portable([0_u8; 16]);
        let h_reversed = reverse_block(&h);
        let backend = detect_backend();
        Self {
            round_keys: cipher.round_keys,
            h,
            h_reversed,
            backend,
        }
    }

    fn encrypt_block(&self, state: [u8; 16]) -> [u8; 16] {
        match self.backend {
            CipherBackend::Portable => self.encrypt_block_portable(state),
            CipherBackend::Aes | CipherBackend::AesGhash => {
                // SAFETY: backend selection checks the exact AES CPU feature.
                unsafe { self.encrypt_block_accelerated(state) }
            }
        }
    }

    fn encrypt_block_portable(&self, mut state: [u8; 16]) -> [u8; 16] {
        add_round_key(&mut state, &self.round_keys[..16]);
        for round in 1..10 {
            sub_bytes(&mut state);
            shift_rows(&mut state);
            mix_columns(&mut state);
            add_round_key(&mut state, &self.round_keys[round * 16..(round + 1) * 16]);
        }
        sub_bytes(&mut state);
        shift_rows(&mut state);
        add_round_key(&mut state, &self.round_keys[160..176]);
        state
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "aes")]
    unsafe fn encrypt_block_accelerated(&self, state: [u8; 16]) -> [u8; 16] {
        use std::arch::x86_64::*;
        unsafe {
            let mut block = _mm_loadu_si128(state.as_ptr().cast());
            block = _mm_xor_si128(block, _mm_loadu_si128(self.round_keys.as_ptr().cast()));
            for round in 1..10 {
                block = _mm_aesenc_si128(
                    block,
                    _mm_loadu_si128(self.round_keys.as_ptr().add(round * 16).cast()),
                );
            }
            block = _mm_aesenclast_si128(
                block,
                _mm_loadu_si128(self.round_keys.as_ptr().add(160).cast()),
            );
            let mut output = [0_u8; 16];
            _mm_storeu_si128(output.as_mut_ptr().cast(), block);
            output
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[target_feature(enable = "aes")]
    unsafe fn encrypt_block_accelerated(&self, state: [u8; 16]) -> [u8; 16] {
        use std::arch::aarch64::*;
        unsafe {
            let mut block = vld1q_u8(state.as_ptr());
            for round in 0..9 {
                block = vaeseq_u8(block, vld1q_u8(self.round_keys.as_ptr().add(round * 16)));
                block = vaesmcq_u8(block);
            }
            block = vaeseq_u8(block, vld1q_u8(self.round_keys.as_ptr().add(144)));
            block = veorq_u8(block, vld1q_u8(self.round_keys.as_ptr().add(160)));
            let mut output = [0_u8; 16];
            vst1q_u8(output.as_mut_ptr(), block);
            output
        }
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    unsafe fn encrypt_block_accelerated(&self, state: [u8; 16]) -> [u8; 16] {
        self.encrypt_block_portable(state)
    }

    pub(crate) fn seal(&self, nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut ciphertext = vec![0_u8; plaintext.len()];
        self.crypt(nonce, plaintext, &mut ciphertext);
        let tag = self.authentication_tag(nonce, aad, &ciphertext);
        ciphertext.extend_from_slice(&tag);
        ciphertext
    }

    pub(crate) fn open(
        &self,
        nonce: &[u8; 12],
        aad: &[u8],
        ciphertext_and_tag: &[u8],
    ) -> Option<Vec<u8>> {
        if ciphertext_and_tag.len() < 16 {
            return None;
        }
        let split = ciphertext_and_tag.len() - 16;
        let (ciphertext, supplied_tag) = ciphertext_and_tag.split_at(split);
        let expected_tag = self.authentication_tag(nonce, aad, ciphertext);
        if !constant_time_eq(supplied_tag, &expected_tag) {
            return None;
        }
        let mut plaintext = vec![0_u8; ciphertext.len()];
        self.crypt(nonce, ciphertext, &mut plaintext);
        Some(plaintext)
    }

    fn crypt(&self, nonce: &[u8; 12], input: &[u8], output: &mut [u8]) {
        let mut counter = [0_u8; 16];
        counter[..12].copy_from_slice(nonce);
        counter[15] = 2;
        for (block_index, (source, destination)) in
            input.chunks(16).zip(output.chunks_mut(16)).enumerate()
        {
            if block_index > 0 {
                increment_counter(&mut counter);
            }
            let key_stream = self.encrypt_block(counter);
            for index in 0..source.len() {
                destination[index] = source[index] ^ key_stream[index];
            }
        }
    }

    fn authentication_tag(&self, nonce: &[u8; 12], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
        let mut hash = [0_u8; 16];
        self.ghash_update(&mut hash, aad);
        self.ghash_update(&mut hash, ciphertext);
        let mut lengths = [0_u8; 16];
        lengths[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
        lengths[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
        for index in 0..16 {
            hash[index] ^= lengths[index];
        }
        self.ghash_multiply(&mut hash);
        let mut initial_counter = [0_u8; 16];
        initial_counter[..12].copy_from_slice(nonce);
        initial_counter[15] = 1;
        let mut tag = self.encrypt_block(initial_counter);
        for index in 0..16 {
            tag[index] ^= hash[index];
        }
        tag
    }

    fn ghash_update(&self, hash: &mut [u8; 16], data: &[u8]) {
        for chunk in data.chunks(16) {
            for (index, byte) in chunk.iter().enumerate() {
                hash[index] ^= byte;
            }
            self.ghash_multiply(hash);
        }
    }

    fn ghash_multiply(&self, hash: &mut [u8; 16]) {
        match self.backend {
            CipherBackend::AesGhash => {
                // SAFETY: AesGhash is selected only with AES and carry-less multiply support.
                unsafe { ghash_multiply_accelerated(hash, &self.h_reversed) }
            }
            CipherBackend::Portable | CipherBackend::Aes => ghash_multiply(hash, &self.h),
        }
    }
}

fn add_round_key(state: &mut [u8; 16], key: &[u8]) {
    for (byte, key_byte) in state.iter_mut().zip(key) {
        *byte ^= key_byte;
    }
}

fn sub_bytes(state: &mut [u8; 16]) {
    for byte in state {
        *byte = SBOX[*byte as usize];
    }
}

fn shift_rows(state: &mut [u8; 16]) {
    let old = *state;
    for row in 0..4 {
        for column in 0..4 {
            state[row + 4 * column] = old[row + 4 * ((column + row) % 4)];
        }
    }
}

fn xtime(value: u8) -> u8 {
    (value << 1) ^ if value & 0x80 != 0 { 0x1b } else { 0 }
}

fn mix_columns(state: &mut [u8; 16]) {
    for column in state.as_chunks_mut::<4>().0 {
        let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
        let all = a ^ b ^ c ^ d;
        column[0] ^= all ^ xtime(a ^ b);
        column[1] ^= all ^ xtime(b ^ c);
        column[2] ^= all ^ xtime(c ^ d);
        column[3] ^= all ^ xtime(d ^ a);
    }
}

fn increment_counter(counter: &mut [u8; 16]) {
    for byte in counter[12..].iter_mut().rev() {
        let (next, overflow) = byte.overflowing_add(1);
        *byte = next;
        if !overflow {
            break;
        }
    }
}

fn ghash_multiply(x: &mut [u8; 16], y: &[u8; 16]) {
    let mut z = [0_u8; 16];
    let mut v = *y;
    for byte in *x {
        for bit in 0..8 {
            if byte & (0x80 >> bit) != 0 {
                for index in 0..16 {
                    z[index] ^= v[index];
                }
            }
            let low_bit = v[15] & 1;
            let mut carry = 0_u8;
            for byte in &mut v {
                let next_carry = *byte & 1;
                *byte = (*byte >> 1) | carry;
                carry = next_carry << 7;
            }
            if low_bit != 0 {
                v[0] ^= 0xe1;
            }
        }
    }
    *x = z;
}

fn detect_backend() -> CipherBackend {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    let backend = detect_backend_raw();
    if !LOGGED.swap(true, Ordering::Relaxed) {
        let label = match backend {
            CipherBackend::Portable => "portable",
            CipherBackend::Aes => "aes",
            CipherBackend::AesGhash => "aes-ghash",
        };
        liucast_log::info!("net::tls::aes_gcm", "aes-gcm backend={label}");
    }
    backend
}

fn detect_backend_raw() -> CipherBackend {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("aes") {
            if std::arch::is_x86_feature_detected!("pclmulqdq") {
                return CipherBackend::AesGhash;
            }
            return CipherBackend::Aes;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("aes") {
            if std::arch::is_aarch64_feature_detected!("pmull") {
                return CipherBackend::AesGhash;
            }
            return CipherBackend::Aes;
        }
    }
    CipherBackend::Portable
}

// GHASH numbers bits from the most-significant end. Reversing both operands
// turns its right-shift recurrence into ordinary carry-less polynomial
// multiplication modulo x^128 + x^7 + x^2 + x + 1.
fn reverse_block(block: &[u8; 16]) -> [u64; 2] {
    let high = u64::from_be_bytes(block[..8].try_into().unwrap());
    let low = u64::from_be_bytes(block[8..].try_into().unwrap());
    [high.reverse_bits(), low.reverse_bits()]
}

fn unreverse_block(limbs: [u64; 2]) -> [u8; 16] {
    let mut block = [0_u8; 16];
    block[..8].copy_from_slice(&limbs[0].reverse_bits().to_be_bytes());
    block[8..].copy_from_slice(&limbs[1].reverse_bits().to_be_bytes());
    block
}

fn reduce_ghash_product(mut limbs: [u64; 4]) -> [u64; 2] {
    // Fold x^(128+k) into x^k + x^(k+1) + x^(k+2) + x^(k+7).
    // The first fold leaves at most six high bits; the second clears them.
    for _ in 0..2 {
        let high = [limbs[2], limbs[3]];
        limbs[2] = 0;
        limbs[3] = 0;
        for shift in [0_u32, 1, 2, 7] {
            let mut shifted = [0_u64; 4];
            if shift == 0 {
                shifted[0] = high[0];
                shifted[1] = high[1];
            } else {
                shifted[0] = high[0] << shift;
                shifted[1] = (high[1] << shift) | (high[0] >> (64 - shift));
                shifted[2] = high[1] >> (64 - shift);
            }
            for index in 0..4 {
                limbs[index] ^= shifted[index];
            }
        }
    }
    debug_assert_eq!([limbs[2], limbs[3]], [0, 0]);
    [limbs[0], limbs[1]]
}

fn product_limbs(p00: u128, p11: u128, p01: u128) -> [u64; 4] {
    let middle = p01 ^ p00 ^ p11;
    [
        p00 as u64,
        (p00 >> 64) as u64 ^ middle as u64,
        p11 as u64 ^ (middle >> 64) as u64,
        (p11 >> 64) as u64,
    ]
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq")]
unsafe fn ghash_multiply_accelerated(hash: &mut [u8; 16], h_reversed: &[u64; 2]) {
    use std::arch::x86_64::*;
    unsafe {
        let x = reverse_block(hash);
        let a = _mm_set_epi64x(x[1] as i64, x[0] as i64);
        let b = _mm_set_epi64x(h_reversed[1] as i64, h_reversed[0] as i64);
        let p00: u128 = std::mem::transmute(_mm_clmulepi64_si128(a, b, 0x00));
        let p11: u128 = std::mem::transmute(_mm_clmulepi64_si128(a, b, 0x11));
        let a_cross = _mm_xor_si128(a, _mm_srli_si128(a, 8));
        let b_cross = _mm_xor_si128(b, _mm_srli_si128(b, 8));
        let p01: u128 = std::mem::transmute(_mm_clmulepi64_si128(a_cross, b_cross, 0x00));
        *hash = unreverse_block(reduce_ghash_product(product_limbs(p00, p11, p01)));
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "aes")]
unsafe fn ghash_multiply_accelerated(hash: &mut [u8; 16], h_reversed: &[u64; 2]) {
    use std::arch::aarch64::vmull_p64;
    let x = reverse_block(hash);
    let p00 = vmull_p64(x[0], h_reversed[0]);
    let p11 = vmull_p64(x[1], h_reversed[1]);
    let p01 = vmull_p64(x[0] ^ x[1], h_reversed[0] ^ h_reversed[1]);
    *hash = unreverse_block(reduce_ghash_product(product_limbs(p00, p11, p01)));
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
unsafe fn ghash_multiply_accelerated(_hash: &mut [u8; 16], _h_reversed: &[u64; 2]) {
    unreachable!("carry-less multiply backend selected without CPU support")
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
    fn profile_tls_record_crypto() {
        let cipher = Aes128Gcm::new(&[0x42; 16]);
        let plaintext = vec![0x5a; 16 * 1024];
        let start = std::time::Instant::now();
        let mut checksum = 0_u8;
        for _ in 0..128 {
            let encrypted = cipher.seal(&[7; 12], b"record", &plaintext);
            checksum ^= encrypted[encrypted.len() / 2];
        }
        let elapsed = start.elapsed();
        println!(
            "aes-gcm: 128 x 16KiB records in {:?} ({:.2} MiB/s) checksum={checksum}",
            elapsed,
            128.0 * 16.0 / 1024.0 / elapsed.as_secs_f64()
        );
    }

    #[test]
    fn aes_128_fips_197_vector() {
        let key: [u8; 16] = decode_hex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap();
        let cipher = Aes128Gcm::new(&key);
        let plaintext: [u8; 16] = decode_hex("00112233445566778899aabbccddeeff")
            .try_into()
            .unwrap();
        assert_eq!(
            hex(&cipher.encrypt_block(plaintext)),
            "69c4e0d86a7b0430d8cdb78070b4c55a"
        );
    }

    #[test]
    fn accelerated_aes_gcm_matches_scalar_bit_for_bit() {
        if matches!(detect_backend(), CipherBackend::Portable) {
            return;
        }
        let accelerated = Aes128Gcm::new(&[0x42; 16]);
        let mut portable = accelerated.clone();
        portable.backend = CipherBackend::Portable;
        for length in [0_usize, 1, 15, 16, 17, 31, 32, 255, 1024] {
            let plaintext: Vec<u8> = (0..length)
                .map(|index| (index as u8).wrapping_mul(37).wrapping_add(length as u8))
                .collect();
            let aad: Vec<u8> = (0..length % 37).map(|index| index as u8).collect();
            let nonce = [length as u8; 12];
            let expected = portable.seal(&nonce, &aad, &plaintext);
            let actual = accelerated.seal(&nonce, &aad, &plaintext);
            assert_eq!(actual, expected, "AES-GCM length {length}");
            assert_eq!(accelerated.open(&nonce, &aad, &actual).unwrap(), plaintext);
        }
    }

    #[test]
    fn accelerated_ghash_matches_scalar_bit_for_bit() {
        if !matches!(detect_backend(), CipherBackend::AesGhash) {
            return;
        }
        for index in 0..128_u8 {
            let h = std::array::from_fn(|i| (i as u8).wrapping_mul(17).wrapping_add(index));
            let x = std::array::from_fn(|i| {
                (i as u8)
                    .wrapping_mul(29)
                    .wrapping_add(index.wrapping_mul(3))
            });
            let h_reversed = reverse_block(&h);
            let mut expected = x;
            let mut actual = x;
            ghash_multiply(&mut expected, &h);
            unsafe { ghash_multiply_accelerated(&mut actual, &h_reversed) };
            assert_eq!(actual, expected, "GHASH vector {index}");
        }
    }

    #[test]
    fn gcm_standard_vectors_and_negative_tag() {
        let zero = Aes128Gcm::new(&[0; 16]);
        assert_eq!(
            hex(&zero.seal(&[0; 12], b"", b"")),
            "58e2fccefa7e3061367f1d57a4e7455a"
        );
        assert_eq!(
            hex(&zero.seal(&[0; 12], b"", &[0; 16])),
            concat!(
                "0388dace60b6a392f328c2b971b2fe78",
                "ab6e47d42cec13bdf53a67b21257bddf"
            )
        );

        let key: [u8; 16] = decode_hex("feffe9928665731c6d6a8f9467308308")
            .try_into()
            .unwrap();
        let nonce: [u8; 12] = decode_hex("cafebabefacedbaddecaf888").try_into().unwrap();
        let plaintext = decode_hex(concat!(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
            "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255"
        ));
        let cipher = Aes128Gcm::new(&key);
        let encrypted = cipher.seal(&nonce, b"", &plaintext);
        assert_eq!(
            hex(&encrypted),
            concat!(
                "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
                "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985",
                "4d5c2af327cd64a62cf35abd2ba6fab4"
            )
        );
        assert_eq!(cipher.open(&nonce, b"", &encrypted).unwrap(), plaintext);
        let mut corrupted = encrypted;
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        assert!(cipher.open(&nonce, b"", &corrupted).is_none());
    }

    #[test]
    fn gcm_aad_must_match() {
        let cipher = Aes128Gcm::new(&[7; 16]);
        let encrypted = cipher.seal(&[3; 12], b"header", b"payload");
        assert!(cipher.open(&[3; 12], b"changed", &encrypted).is_none());
        assert_eq!(
            cipher.open(&[3; 12], b"header", &encrypted).unwrap(),
            b"payload"
        );
    }
}
