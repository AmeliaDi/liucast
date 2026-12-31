use super::crypto::{constant_time_eq, sha256};

type Limbs = [u64; 4];

const P: Limbs = [
    0xffff_ffff_ffff_ffff,
    0x0000_0000_ffff_ffff,
    0x0000_0000_0000_0000,
    0xffff_ffff_0000_0001,
];
const N: Limbs = [
    0xf3b9_cac2_fc63_2551,
    0xbce6_faad_a717_9e84,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_0000_0000,
];
const N_MINUS_TWO: Limbs = [
    0xf3b9_cac2_fc63_254f,
    0xbce6_faad_a717_9e84,
    0xffff_ffff_ffff_ffff,
    0xffff_ffff_0000_0000,
];
const GX: Limbs = [
    0xf4a1_3945_d898_c296,
    0x7703_7d81_2deb_33a0,
    0xf8bc_e6e5_63a4_40f2,
    0x6b17_d1f2_e12c_4247,
];
const GY: Limbs = [
    0xcbb6_4068_37bf_51f5,
    0x2bce_3357_6b31_5ece,
    0x8ee7_eb4a_7c0f_9e16,
    0x4fe3_42e2_fe1a_7f9b,
];
const B: Limbs = [
    0x3bce_3c3e_27d2_604b,
    0x651d_06b0_cc53_b0f6,
    0xb3eb_bd55_7698_86bc,
    0x5ac6_35d8_aa3a_93e7,
];

#[derive(Clone)]
struct Modulus {
    value: Limbs,
    inverse: u64,
    r_squared: Limbs,
}

impl Modulus {
    fn new(value: Limbs) -> Self {
        let mut inverse = 1_u64;
        for _ in 0..6 {
            inverse = inverse.wrapping_mul(2_u64.wrapping_sub(value[0].wrapping_mul(inverse)));
        }
        inverse = inverse.wrapping_neg();
        let r = reduce_once_or_more(double_repeated([1, 0, 0, 0], value, 256), value);
        let r_squared = reduce_once_or_more(double_repeated(r, value, 256), value);
        Self {
            value,
            inverse,
            r_squared,
        }
    }

    fn to_montgomery(&self, value: Limbs) -> Limbs {
        montgomery_multiply(value, self.r_squared, self)
    }

    fn montgomery_to_normal(&self, value: Limbs) -> Limbs {
        montgomery_multiply(value, [1, 0, 0, 0], self)
    }

    fn add(&self, left: Limbs, right: Limbs) -> Limbs {
        let (mut result, carry) = add_limbs(left, right);
        if carry != 0 || compare(result, self.value) != std::cmp::Ordering::Less {
            result = subtract_with_carry(result, self.value, carry).0;
        }
        result
    }

    fn subtract(&self, left: Limbs, right: Limbs) -> Limbs {
        let (mut result, borrow) = subtract_limbs(left, right);
        if borrow != 0 {
            result = add_limbs(result, self.value).0;
        }
        result
    }

    fn multiply(&self, left: Limbs, right: Limbs) -> Limbs {
        montgomery_multiply(left, right, self)
    }

    fn square(&self, value: Limbs) -> Limbs {
        self.multiply(value, value)
    }
}

fn double_repeated(mut value: Limbs, modulus: Limbs, count: usize) -> Limbs {
    for _ in 0..count {
        let (sum, carry) = add_limbs(value, value);
        value = if carry != 0 || compare(sum, modulus) != std::cmp::Ordering::Less {
            subtract_with_carry(sum, modulus, carry).0
        } else {
            sum
        };
    }
    value
}

fn reduce_once_or_more(mut value: Limbs, modulus: Limbs) -> Limbs {
    while compare(value, modulus) != std::cmp::Ordering::Less {
        value = subtract_limbs(value, modulus).0;
    }
    value
}

fn montgomery_multiply(left: Limbs, right: Limbs, modulus: &Modulus) -> Limbs {
    let mut wide = [0_u64; 9];
    for i in 0..4 {
        let mut carry = 0_u128;
        for j in 0..4 {
            let sum = u128::from(wide[i + j]) + u128::from(left[i]) * u128::from(right[j]) + carry;
            wide[i + j] = sum as u64;
            carry = sum >> 64;
        }
        let mut index = i + 4;
        while carry != 0 {
            let sum = u128::from(wide[index]) + carry;
            wide[index] = sum as u64;
            carry = sum >> 64;
            index += 1;
        }
    }
    for i in 0..4 {
        let multiplier = wide[i].wrapping_mul(modulus.inverse);
        let mut carry = 0_u128;
        for j in 0..4 {
            let sum = u128::from(wide[i + j])
                + u128::from(multiplier) * u128::from(modulus.value[j])
                + carry;
            wide[i + j] = sum as u64;
            carry = sum >> 64;
        }
        let mut index = i + 4;
        while carry != 0 {
            let sum = u128::from(wide[index]) + carry;
            wide[index] = sum as u64;
            carry = sum >> 64;
            index += 1;
        }
    }
    let mut result = [wide[4], wide[5], wide[6], wide[7]];
    let high = wide[8];
    if high != 0 || compare(result, modulus.value) != std::cmp::Ordering::Less {
        let (reduced, final_high) = subtract_with_carry(result, modulus.value, high);
        result = reduced;
        debug_assert_eq!(final_high, 0);
    }
    result
}

fn add_limbs(left: Limbs, right: Limbs) -> (Limbs, u64) {
    let mut output = [0_u64; 4];
    let mut carry = 0_u128;
    for index in 0..4 {
        let sum = u128::from(left[index]) + u128::from(right[index]) + carry;
        output[index] = sum as u64;
        carry = sum >> 64;
    }
    (output, carry as u64)
}

fn subtract_limbs(left: Limbs, right: Limbs) -> (Limbs, u64) {
    let mut output = [0_u64; 4];
    let mut borrow = 0_u128;
    for index in 0..4 {
        let subtrahend = u128::from(right[index]) + borrow;
        let original = u128::from(left[index]);
        output[index] = original.wrapping_sub(subtrahend) as u64;
        borrow = u128::from(original < subtrahend);
    }
    (output, borrow as u64)
}

fn subtract_with_carry(left: Limbs, right: Limbs, carry: u64) -> (Limbs, u64) {
    let (result, borrow) = subtract_limbs(left, right);
    (result, carry.wrapping_sub(borrow))
}

fn compare(left: Limbs, right: Limbs) -> std::cmp::Ordering {
    for index in (0..4).rev() {
        match left[index].cmp(&right[index]) {
            std::cmp::Ordering::Equal => {}
            ordering => return ordering,
        }
    }
    std::cmp::Ordering::Equal
}

#[derive(Clone, Copy)]
struct Field<'a> {
    value: Limbs,
    modulus: &'a Modulus,
}

impl<'a> Field<'a> {
    fn new(value: Limbs, modulus: &'a Modulus) -> Self {
        Self {
            value: modulus.to_montgomery(value),
            modulus,
        }
    }

    fn zero(modulus: &'a Modulus) -> Self {
        Self {
            value: [0; 4],
            modulus,
        }
    }

    fn one(modulus: &'a Modulus) -> Self {
        Self::new([1, 0, 0, 0], modulus)
    }

    fn add(self, other: Self) -> Self {
        Self {
            value: self.modulus.add(self.value, other.value),
            modulus: self.modulus,
        }
    }

    fn subtract(self, other: Self) -> Self {
        Self {
            value: self.modulus.subtract(self.value, other.value),
            modulus: self.modulus,
        }
    }

    fn multiply(self, other: Self) -> Self {
        Self {
            value: self.modulus.multiply(self.value, other.value),
            modulus: self.modulus,
        }
    }

    fn square(self) -> Self {
        self.multiply(self)
    }

    fn multiply_small(self, scalar: u64) -> Self {
        self.multiply(Self::new([scalar, 0, 0, 0], self.modulus))
    }

    fn invert(self) -> Self {
        self.power([
            0xffff_ffff_ffff_fffd,
            0x0000_0000_ffff_ffff,
            0x0000_0000_0000_0000,
            0xffff_ffff_0000_0001,
        ])
    }

    fn power(self, exponent: Limbs) -> Self {
        let mut result = Self::one(self.modulus);
        for bit in (0..256).rev() {
            result = result.square();
            if exponent[bit / 64] & (1_u64 << (bit % 64)) != 0 {
                result = result.multiply(self);
            }
        }
        result
    }

    fn equal(self, other: Self) -> bool {
        self.value == other.value
    }

    fn is_zero(self) -> bool {
        self.value == [0; 4]
    }
}

#[derive(Clone, Copy)]
struct Point<'a> {
    x: Field<'a>,
    y: Field<'a>,
    z: Field<'a>,
}

impl<'a> Point<'a> {
    fn infinity(modulus: &'a Modulus) -> Self {
        Self {
            x: Field::zero(modulus),
            y: Field::one(modulus),
            z: Field::zero(modulus),
        }
    }

    fn from_affine(x: Limbs, y: Limbs, modulus: &'a Modulus) -> Self {
        Self {
            x: Field::new(x, modulus),
            y: Field::new(y, modulus),
            z: Field::one(modulus),
        }
    }

    fn is_infinity(self) -> bool {
        self.z.is_zero()
    }

    fn double(self) -> Self {
        if self.is_infinity() || self.y.is_zero() {
            return Self::infinity(self.z.modulus);
        }
        let a = self.x.square();
        let b = self.y.square();
        let c = b.square();
        let d = self
            .x
            .add(b)
            .square()
            .subtract(a)
            .subtract(c)
            .multiply_small(2);
        let z_squared = self.z.square();
        let e = self
            .x
            .subtract(z_squared)
            .multiply(self.x.add(z_squared))
            .multiply_small(3);
        let f = e.square();
        let x = f.subtract(d.multiply_small(2));
        let y = e.multiply(d.subtract(x)).subtract(c.multiply_small(8));
        let z = self.y.multiply(self.z).multiply_small(2);
        Self { x, y, z }
    }

    fn add(self, other: Self) -> Self {
        if self.is_infinity() {
            return other;
        }
        if other.is_infinity() {
            return self;
        }
        let z1_squared = self.z.square();
        let z2_squared = other.z.square();
        let u1 = self.x.multiply(z2_squared);
        let u2 = other.x.multiply(z1_squared);
        let s1 = self.y.multiply(other.z).multiply(z2_squared);
        let s2 = other.y.multiply(self.z).multiply(z1_squared);
        if u1.equal(u2) {
            return if s1.equal(s2) {
                self.double()
            } else {
                Self::infinity(self.z.modulus)
            };
        }
        let h = u2.subtract(u1);
        let i = h.multiply_small(2).square();
        let j = h.multiply(i);
        let r = s2.subtract(s1).multiply_small(2);
        let v = u1.multiply(i);
        let x = r.square().subtract(j).subtract(v.multiply_small(2));
        let y = r
            .multiply(v.subtract(x))
            .subtract(s1.multiply(j).multiply_small(2));
        let z = self
            .z
            .add(other.z)
            .square()
            .subtract(z1_squared)
            .subtract(z2_squared)
            .multiply(h);
        Self { x, y, z }
    }

    fn scalar_multiply(self, scalar: Limbs) -> Self {
        let mut result = Self::infinity(self.z.modulus);
        for bit in (0..256).rev() {
            result = result.double();
            if scalar[bit / 64] & (1_u64 << (bit % 64)) != 0 {
                result = result.add(self);
            }
        }
        result
    }

    fn affine_x(self) -> Option<Limbs> {
        if self.is_infinity() {
            return None;
        }
        let inverse_z = self.z.invert();
        let inverse_z_squared = inverse_z.square();
        Some(
            self.z
                .modulus
                .montgomery_to_normal(self.x.multiply(inverse_z_squared).value),
        )
    }
}

pub(crate) fn verify_p256_sha256(
    message: &[u8],
    uncompressed_public_key: &[u8],
    signature_der: &[u8],
) -> bool {
    let Some((r, s)) = parse_der_signature(signature_der) else {
        return false;
    };
    verify_p256_with_hash(&sha256(message), uncompressed_public_key, r, s)
}

fn verify_p256_with_hash(hash: &[u8; 32], public_key: &[u8], r: &[u8], s: &[u8]) -> bool {
    if public_key.len() != 65 || public_key[0] != 4 {
        return false;
    }
    let (Some(r), Some(s), Some(qx), Some(qy)) = (
        scalar_from_be(r),
        scalar_from_be(s),
        coordinate_from_be(&public_key[1..33], P),
        coordinate_from_be(&public_key[33..], P),
    ) else {
        return false;
    };
    if compare(r, N) != std::cmp::Ordering::Less
        || compare(s, N) != std::cmp::Ordering::Less
        || r == [0; 4]
        || s == [0; 4]
    {
        return false;
    }
    let field = Modulus::new(P);
    let order = Modulus::new(N);
    let q = Point::from_affine(qx, qy, &field);
    let b = Field::new(B, &field);
    let curve_ok = q.y.square().equal(
        q.x.square()
            .multiply(q.x)
            .subtract(q.x.multiply_small(3))
            .add(b),
    );
    if !curve_ok {
        return false;
    }

    let inverse_s = scalar_power(s, N_MINUS_TWO, &order);
    let z = reduce_once_or_more(limbs_from_be(hash), N);
    let u1 = order.multiply(order.to_montgomery(z), inverse_s);
    let u2 = order.multiply(order.to_montgomery(r), inverse_s);
    let u1 = order.montgomery_to_normal(u1);
    let u2 = order.montgomery_to_normal(u2);
    let generator = Point::from_affine(GX, GY, &field);
    let sum = generator.scalar_multiply(u1).add(q.scalar_multiply(u2));
    let Some(x) = sum.affine_x() else {
        return false;
    };
    let x = if compare(x, N) != std::cmp::Ordering::Less {
        subtract_limbs(x, N).0
    } else {
        x
    };
    constant_time_eq(&limbs_to_be(x), &limbs_to_be(r))
}

fn scalar_power(value: Limbs, exponent: Limbs, modulus: &Modulus) -> Limbs {
    let base = modulus.to_montgomery(value);
    let mut result = modulus.to_montgomery([1, 0, 0, 0]);
    for bit in (0..256).rev() {
        result = modulus.square(result);
        if exponent[bit / 64] & (1_u64 << (bit % 64)) != 0 {
            result = modulus.multiply(result, base);
        }
    }
    result
}

fn coordinate_from_be(bytes: &[u8], upper_bound: Limbs) -> Option<Limbs> {
    if bytes.len() != 32 {
        return None;
    }
    let value = limbs_from_be(bytes);
    (compare(value, upper_bound) == std::cmp::Ordering::Less).then_some(value)
}

fn scalar_from_be(bytes: &[u8]) -> Option<Limbs> {
    let first_nonzero = bytes.iter().position(|byte| *byte != 0)?;
    let bytes = &bytes[first_nonzero..];
    if bytes.len() > 32 {
        return None;
    }
    let mut padded = [0_u8; 32];
    padded[32 - bytes.len()..].copy_from_slice(bytes);
    Some(limbs_from_be(&padded))
}

fn limbs_from_be(bytes: &[u8]) -> Limbs {
    let mut output = [0_u64; 4];
    for (index, chunk) in bytes.rchunks(8).enumerate().take(4) {
        let mut word = [0_u8; 8];
        word[8 - chunk.len()..].copy_from_slice(chunk);
        output[index] = u64::from_be_bytes(word);
    }
    output
}

fn limbs_to_be(limbs: Limbs) -> [u8; 32] {
    let mut output = [0_u8; 32];
    for index in 0..4 {
        output[index * 8..(index + 1) * 8].copy_from_slice(&limbs[3 - index].to_be_bytes());
    }
    output
}

fn parse_der_signature(signature: &[u8]) -> Option<(&[u8], &[u8])> {
    if signature.first() != Some(&0x30) {
        return None;
    }
    let (sequence, trailing) = split_der_prefix(signature)?;
    if !trailing.is_empty() {
        return None;
    }
    let (r, after_r) = take_der_integer(sequence)?;
    let (s, after_s) = take_der_integer(after_r)?;
    if !after_s.is_empty() {
        return None;
    }
    Some((r, s))
}

fn take_der_integer(input: &[u8]) -> Option<(&[u8], &[u8])> {
    if input.first() != Some(&2) {
        return None;
    }
    let (content, rest) = split_der_prefix(input)?;
    if content.is_empty()
        || content[0] & 0x80 != 0
        || (content.len() > 1 && content[0] == 0 && content[1] & 0x80 == 0)
    {
        return None;
    }
    Some((content, rest))
}

fn split_der_prefix(input: &[u8]) -> Option<(&[u8], &[u8])> {
    if input.len() < 2 || input[0] == 0 {
        return None;
    }
    let (length, header) = match input[1] {
        value @ 0..=0x7f => (usize::from(value), 2),
        0x81 if input.len() >= 3 => {
            if input[2] < 0x80 {
                return None;
            }
            (usize::from(input[2]), 3)
        }
        _ => return None,
    };
    if input.len() < header + length {
        return None;
    }
    Some((&input[header..header + length], &input[header + length..]))
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn p256_public_key_for_test(private_key: &[u8; 32]) -> [u8; 65] {
    let private = scalar_from_be(private_key).unwrap();
    assert!(compare(private, N) == std::cmp::Ordering::Less);
    let field = Modulus::new(P);
    let generator = Point::from_affine(GX, GY, &field);
    let public = generator.scalar_multiply(private);
    let inverse_z = public.z.invert();
    let inverse_z_squared = inverse_z.square();
    let public_x = field.montgomery_to_normal(public.x.multiply(inverse_z_squared).value);
    let public_y = field.montgomery_to_normal(
        public
            .y
            .multiply(inverse_z_squared)
            .multiply(inverse_z)
            .value,
    );
    let mut public_key = [0_u8; 65];
    public_key[0] = 4;
    public_key[1..33].copy_from_slice(&limbs_to_be(public_x));
    public_key[33..].copy_from_slice(&limbs_to_be(public_y));
    public_key
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn sign_p256_sha256_for_test(
    message: &[u8],
    private_key: &[u8; 32],
    nonce: &[u8; 32],
) -> [u8; 64] {
    let private = scalar_from_be(private_key).unwrap();
    let nonce = scalar_from_be(nonce).unwrap();
    assert!(compare(private, N) == std::cmp::Ordering::Less);
    assert!(compare(nonce, N) == std::cmp::Ordering::Less);
    let field = Modulus::new(P);
    let order = Modulus::new(N);
    let generator = Point::from_affine(GX, GY, &field);
    let nonce_point = generator.scalar_multiply(nonce);
    let mut r = nonce_point.affine_x().unwrap();
    if compare(r, N) != std::cmp::Ordering::Less {
        r = subtract_limbs(r, N).0;
    }
    let hash = reduce_once_or_more(limbs_from_be(&sha256(message)), N);
    let numerator = order.add(
        order.to_montgomery(hash),
        order.multiply(order.to_montgomery(r), order.to_montgomery(private)),
    );
    let inverse_nonce = scalar_power(nonce, N_MINUS_TWO, &order);
    let s = order.montgomery_to_normal(order.multiply(numerator, inverse_nonce));
    assert!(r != [0; 4] && s != [0; 4]);
    let mut signature = [0_u8; 64];
    signature[..32].copy_from_slice(&limbs_to_be(r));
    signature[32..].copy_from_slice(&limbs_to_be(s));
    signature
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

    #[test]
    fn generator_multiples_match_known_coordinates() {
        let field = Modulus::new(P);
        let generator = Point::from_affine(GX, GY, &field);
        let two_g = generator.double();
        assert_eq!(
            limbs_to_be(two_g.affine_x().unwrap()).as_slice(),
            decode_hex("7cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978")
        );
        assert!(generator.scalar_multiply(N).is_infinity());
    }

    #[test]
    fn rfc_6979_p256_sha256_vector_and_negatives() {
        let mut public_key = vec![4];
        public_key.extend_from_slice(&decode_hex(concat!(
            "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6",
            "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"
        )));
        let r = decode_hex("efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716");
        let s = decode_hex("f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8");
        assert!(verify_p256_with_hash(
            &sha256(b"sample"),
            &public_key,
            &r,
            &s
        ));
        let test_r = decode_hex("f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d38367");
        let test_s = decode_hex("019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083");
        assert!(verify_p256_with_hash(
            &sha256(b"test"),
            &public_key,
            &test_r,
            &test_s
        ));
        assert!(!verify_p256_with_hash(
            &sha256(b"changed"),
            &public_key,
            &r,
            &s
        ));
        let mut bad_r = r.clone();
        bad_r[31] ^= 1;
        assert!(!verify_p256_with_hash(
            &sha256(b"sample"),
            &public_key,
            &bad_r,
            &s
        ));
        let mut bad_key = public_key.clone();
        bad_key[1] ^= 1;
        assert!(!verify_p256_with_hash(&sha256(b"sample"), &bad_key, &r, &s));
    }

    #[test]
    fn tls_ecdsa_signature_requires_der_without_trailing_data() {
        let mut public_key = vec![4];
        public_key.extend_from_slice(&decode_hex(concat!(
            "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6",
            "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299"
        )));
        let r = decode_hex("efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716");
        let s = decode_hex("f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8");
        let mut raw = r.clone();
        raw.extend_from_slice(&s);
        assert!(!verify_p256_sha256(b"sample", &public_key, &raw));
        let mut der = vec![0x30, 70, 2, 33, 0];
        der.extend_from_slice(&r);
        der.extend_from_slice(&[2, 33, 0]);
        der.extend_from_slice(&s);
        assert!(verify_p256_sha256(b"sample", &public_key, &der));
        der.push(0);
        assert!(!verify_p256_sha256(b"sample", &public_key, &der));
    }
}
