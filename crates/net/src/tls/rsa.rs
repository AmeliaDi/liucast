use super::crypto::{constant_time_eq, sha256};

const SHA256_DIGEST_INFO_PREFIX: &[u8] = &[
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

#[derive(Clone, Debug)]
pub(crate) struct RsaPublicKey {
    pub(crate) modulus: Vec<u8>,
    pub(crate) exponent: u32,
}

impl RsaPublicKey {
    pub(crate) fn verify_pkcs1_sha256(&self, message: &[u8], signature: &[u8]) -> bool {
        if !self.valid_key() || signature.len() != self.modulus.len() {
            return false;
        }
        let Some(encoded) = self.public_operation(signature) else {
            return false;
        };
        let mut expected = vec![0xff; self.modulus.len()];
        expected[0] = 0;
        expected[1] = 1;
        let trailer_length = SHA256_DIGEST_INFO_PREFIX.len() + 32;
        if expected.len() < trailer_length + 11 {
            return false;
        }
        let separator = expected.len() - trailer_length - 1;
        expected[separator] = 0;
        expected[separator + 1..separator + 1 + SHA256_DIGEST_INFO_PREFIX.len()]
            .copy_from_slice(SHA256_DIGEST_INFO_PREFIX);
        expected[separator + 1 + SHA256_DIGEST_INFO_PREFIX.len()..]
            .copy_from_slice(&sha256(message));
        constant_time_eq(&encoded, &expected)
    }

    pub(crate) fn verify_pss_sha256(&self, message: &[u8], signature: &[u8]) -> bool {
        self.verify_pss_sha256_inner(message, signature).is_ok()
    }

    fn verify_pss_sha256_inner(
        &self,
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), &'static str> {
        if !self.valid_key() || signature.len() != self.modulus.len() {
            return Err("key or signature length");
        }
        let encoded = self
            .public_operation(signature)
            .ok_or("RSA public operation")?;
        let modulus_bits = self.modulus_bits();
        let encoded_bits = modulus_bits.saturating_sub(1);
        let encoded_length = encoded_bits.div_ceil(8);
        if encoded_length < 32 + 32 + 2 || encoded.len() < encoded_length {
            return Err("encoded length");
        }
        let prefix = encoded.len() - encoded_length;
        if encoded[..prefix].iter().any(|byte| *byte != 0) {
            return Err("encoded prefix");
        }
        let encoded = &encoded[prefix..];
        let database_length = encoded_length - 32 - 1;
        let (masked_database, remainder) = encoded.split_at(database_length);
        let hash = &remainder[..32];
        if remainder[32] != 0xbc {
            return Err("trailer");
        }
        let unused_bits = encoded_length * 8 - encoded_bits;
        if unused_bits > 0 && masked_database[0] >> (8 - unused_bits) != 0 {
            return Err("masked database high bits");
        }
        let mask = mgf1_sha256(hash, database_length);
        let mut database: Vec<u8> = masked_database
            .iter()
            .zip(mask)
            .map(|(left, right)| left ^ right)
            .collect();
        if unused_bits > 0 {
            database[0] &= 0xff >> unused_bits;
        }
        let salt_offset = database_length - 32;
        if salt_offset == 0
            || database[..salt_offset - 1].iter().any(|byte| *byte != 0)
            || database[salt_offset - 1] != 1
        {
            return Err("database padding");
        }
        let salt = &database[salt_offset..];
        let mut hash_input = Vec::with_capacity(8 + 32 + 32);
        hash_input.extend_from_slice(&[0; 8]);
        hash_input.extend_from_slice(&sha256(message));
        hash_input.extend_from_slice(salt);
        if constant_time_eq(hash, &sha256(&hash_input)) {
            Ok(())
        } else {
            Err("message hash")
        }
    }

    fn valid_key(&self) -> bool {
        let bits = self.modulus_bits();
        (2048..=8192).contains(&bits)
            && self.exponent >= 3
            && self.exponent & 1 == 1
            && self.modulus.last().is_some_and(|byte| byte & 1 == 1)
    }

    fn modulus_bits(&self) -> usize {
        let Some(first) = self.modulus.first() else {
            return 0;
        };
        (self.modulus.len() - 1) * 8 + (8 - first.leading_zeros() as usize)
    }

    fn public_operation(&self, signature: &[u8]) -> Option<Vec<u8>> {
        let modulus = BigUint::from_be_bytes(&self.modulus);
        let base = BigUint::from_be_bytes(signature);
        if base >= modulus {
            return None;
        }
        let mut result = BigUint::one(modulus.0.len());
        let mut started = false;
        for bit in (0..32).rev() {
            if !started && self.exponent & (1_u32 << bit) == 0 {
                continue;
            }
            started = true;
            result = result.multiply_mod(&result, &modulus);
            if self.exponent & (1_u32 << bit) != 0 {
                result = result.multiply_mod(&base, &modulus);
            }
        }
        Some(result.to_be_bytes(self.modulus.len()))
    }
}

fn mgf1_sha256(seed: &[u8], length: usize) -> Vec<u8> {
    let mut output = Vec::with_capacity(length);
    let mut counter = 0_u32;
    while output.len() < length {
        let mut input = Vec::with_capacity(seed.len() + 4);
        input.extend_from_slice(seed);
        input.extend_from_slice(&counter.to_be_bytes());
        output.extend_from_slice(&sha256(&input));
        counter = counter.wrapping_add(1);
    }
    output.truncate(length);
    output
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BigUint(Vec<u64>);

impl BigUint {
    fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut limbs = vec![0_u64; bytes.len().div_ceil(8)];
        for (index, chunk) in bytes.rchunks(8).enumerate() {
            let mut word = [0_u8; 8];
            word[8 - chunk.len()..].copy_from_slice(chunk);
            limbs[index] = u64::from_be_bytes(word);
        }
        Self(limbs)
    }

    fn one(length: usize) -> Self {
        let mut limbs = vec![0; length];
        limbs[0] = 1;
        Self(limbs)
    }

    fn to_be_bytes(&self, length: usize) -> Vec<u8> {
        let mut output = vec![0_u8; length];
        for (index, chunk) in output.rchunks_mut(8).enumerate() {
            let Some(limb) = self.0.get(index) else {
                break;
            };
            let bytes = limb.to_be_bytes();
            chunk.copy_from_slice(&bytes[8 - chunk.len()..]);
        }
        output
    }

    fn subtract(&mut self, other: &Self) {
        let mut borrow = 0_u128;
        for (left, right) in self.0.iter_mut().zip(&other.0) {
            let subtrahend = u128::from(*right) + borrow;
            let original = u128::from(*left);
            *left = original.wrapping_sub(subtrahend) as u64;
            borrow = u128::from(original < subtrahend);
        }
        debug_assert_eq!(borrow, 0);
    }

    fn add_mod(left: &Self, right: &Self, modulus: &Self) -> Self {
        let mut result = Self(vec![0; modulus.0.len()]);
        let mut carry = 0_u128;
        for index in 0..result.0.len() {
            let sum = u128::from(left.0[index]) + u128::from(right.0[index]) + carry;
            result.0[index] = sum as u64;
            carry = sum >> 64;
        }
        if carry != 0 {
            // The mathematical sum is below 2*modulus. Include the carry in a
            // widened subtraction so moduli with their top bit set are handled.
            let mut borrow = 0_u128;
            for index in 0..result.0.len() {
                let subtrahend = u128::from(modulus.0[index]) + borrow;
                let original = u128::from(result.0[index]);
                result.0[index] = original.wrapping_sub(subtrahend) as u64;
                borrow = u128::from(original < subtrahend);
            }
            debug_assert_eq!(carry, borrow);
        } else if result >= *modulus {
            result.subtract(modulus);
        }
        result
    }

    fn multiply_mod(&self, other: &Self, modulus: &Self) -> Self {
        let mut result = Self(vec![0; modulus.0.len()]);
        let mut addend = self.clone();
        for limb in &other.0 {
            for bit in 0..64 {
                if limb & (1_u64 << bit) != 0 {
                    result = Self::add_mod(&result, &addend, modulus);
                }
                addend = Self::add_mod(&addend, &addend, modulus);
            }
        }
        result
    }
}

impl Ord for BigUint {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        debug_assert_eq!(self.0.len(), other.0.len());
        for (left, right) in self.0.iter().rev().zip(other.0.iter().rev()) {
            match left.cmp(right) {
                std::cmp::Ordering::Equal => {}
                ordering => return ordering,
            }
        }
        std::cmp::Ordering::Equal
    }
}

impl PartialOrd for BigUint {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_integer_modular_exponentiation() {
        let key = RsaPublicKey {
            modulus: 3233_u32.to_be_bytes().to_vec(),
            exponent: 65_537,
        };
        let base = BigUint::from_be_bytes(&2_u16.to_be_bytes());
        let modulus = BigUint::from_be_bytes(&key.modulus);
        let mut result = BigUint::one(modulus.0.len());
        for bit in (0..32).rev() {
            result = result.multiply_mod(&result, &modulus);
            if key.exponent & (1_u32 << bit) != 0 {
                result = result.multiply_mod(&base, &modulus);
            }
        }
        assert_eq!(result.to_be_bytes(2), 1752_u16.to_be_bytes());
    }

    #[test]
    fn mgf1_length_and_output_are_stable() {
        assert_eq!(mgf1_sha256(b"seed", 0), b"");
        assert_eq!(mgf1_sha256(b"seed", 33).len(), 33);
        assert_eq!(&mgf1_sha256(b"seed", 33)[..32], &sha256(b"seed\0\0\0\0"));
    }

    #[test]
    fn malformed_rsa_values_fail_closed() {
        let key = RsaPublicKey {
            modulus: vec![0x80; 256],
            exponent: 65_537,
        };
        assert!(!key.verify_pkcs1_sha256(b"message", &[0; 256]));
        assert!(!key.verify_pss_sha256(b"message", &[0; 256]));
        assert!(!key.verify_pkcs1_sha256(b"message", &[0; 255]));
    }
}
