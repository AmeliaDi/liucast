use super::crypto::constant_time_eq;

const MASK: u64 = (1_u64 << 51) - 1;

#[derive(Clone, Copy, Debug)]
struct Field([u64; 5]);

impl Field {
    const ZERO: Self = Self([0; 5]);
    const ONE: Self = Self([1, 0, 0, 0, 0]);

    fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self([
            load_eight(bytes, 0) & MASK,
            (load_eight(bytes, 6) >> 3) & MASK,
            (load_eight(bytes, 12) >> 6) & MASK,
            (load_eight(bytes, 19) >> 1) & MASK,
            (load_eight(bytes, 24) >> 12) & MASK,
        ])
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut value = self.normalized().0;
        let mut reduced = value;
        reduced[0] += 19;
        for index in 0..4 {
            let carry = reduced[index] >> 51;
            reduced[index] &= MASK;
            reduced[index + 1] += carry;
        }
        if reduced[4] >> 51 != 0 {
            for index in 0..5 {
                value[index] = reduced[index] & MASK;
            }
        }
        let mut bytes = [0_u8; 32];
        for (limb_index, limb) in value.iter().enumerate() {
            for bit in 0..51 {
                let output_bit = limb_index * 51 + bit;
                if output_bit < 255 && limb & (1_u64 << bit) != 0 {
                    bytes[output_bit / 8] |= 1 << (output_bit % 8);
                }
            }
        }
        bytes
    }

    fn normalized(self) -> Self {
        let mut value = self.0;
        for _ in 0..2 {
            for index in 0..4 {
                let carry = value[index] >> 51;
                value[index] &= MASK;
                value[index + 1] += carry;
            }
            let carry = value[4] >> 51;
            value[4] &= MASK;
            value[0] += carry * 19;
        }
        Self(value)
    }

    fn add(self, other: Self) -> Self {
        Self([
            self.0[0] + other.0[0],
            self.0[1] + other.0[1],
            self.0[2] + other.0[2],
            self.0[3] + other.0[3],
            self.0[4] + other.0[4],
        ])
    }

    fn sub(self, other: Self) -> Self {
        Self([
            self.0[0] + 0x000f_ffff_ffff_ffda - other.0[0],
            self.0[1] + 0x000f_ffff_ffff_fffe - other.0[1],
            self.0[2] + 0x000f_ffff_ffff_fffe - other.0[2],
            self.0[3] + 0x000f_ffff_ffff_fffe - other.0[3],
            self.0[4] + 0x000f_ffff_ffff_fffe - other.0[4],
        ])
    }

    fn multiply_small(self, scalar: u64) -> Self {
        self.multiply(Self([scalar, 0, 0, 0, 0]))
    }

    fn multiply(self, other: Self) -> Self {
        let a = self.0;
        let b = other.0;
        let a = a.map(u128::from);
        let b = b.map(u128::from);
        let nineteen = 19_u128;
        let mut h = [
            a[0] * b[0] + nineteen * (a[1] * b[4] + a[2] * b[3] + a[3] * b[2] + a[4] * b[1]),
            a[0] * b[1] + a[1] * b[0] + nineteen * (a[2] * b[4] + a[3] * b[3] + a[4] * b[2]),
            a[0] * b[2] + a[1] * b[1] + a[2] * b[0] + nineteen * (a[3] * b[4] + a[4] * b[3]),
            a[0] * b[3] + a[1] * b[2] + a[2] * b[1] + a[3] * b[0] + nineteen * a[4] * b[4],
            a[0] * b[4] + a[1] * b[3] + a[2] * b[2] + a[3] * b[1] + a[4] * b[0],
        ];
        for index in 0..4 {
            let carry = h[index] >> 51;
            h[index] &= MASK as u128;
            h[index + 1] += carry;
        }
        let carry = h[4] >> 51;
        h[4] &= MASK as u128;
        h[0] += carry * nineteen;
        let carry = h[0] >> 51;
        h[0] &= MASK as u128;
        h[1] += carry;
        Self(h.map(|limb| limb as u64))
    }

    fn square(self) -> Self {
        self.multiply(self)
    }

    fn invert(self) -> Self {
        // p - 2 = 2^255 - 21. The exponent is fixed, so no secret-dependent
        // branches are introduced by scalar multiplication callers.
        let mut result = Self::ONE;
        for bit in (0..255).rev() {
            result = result.square();
            let set = bit >= 5 || bit == 3 || bit == 1 || bit == 0;
            if set {
                result = result.multiply(self);
            }
        }
        result
    }

    fn conditional_swap(left: &mut Self, right: &mut Self, swap: u64) {
        let mask = 0_u64.wrapping_sub(swap);
        for index in 0..5 {
            let difference = mask & (left.0[index] ^ right.0[index]);
            left.0[index] ^= difference;
            right.0[index] ^= difference;
        }
    }
}

fn load_eight(bytes: &[u8; 32], offset: usize) -> u64 {
    let mut slice = [0_u8; 8];
    slice.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(slice)
}

pub(crate) fn x25519(private: &[u8; 32], public_u: &[u8; 32]) -> Option<[u8; 32]> {
    let mut scalar = *private;
    scalar[0] &= 248;
    scalar[31] &= 127;
    scalar[31] |= 64;

    let x1 = Field::from_bytes(public_u);
    let mut x2 = Field::ONE;
    let mut z2 = Field::ZERO;
    let mut x3 = x1;
    let mut z3 = Field::ONE;
    let mut swap = 0_u64;
    for position in (0..255).rev() {
        let bit = u64::from((scalar[position / 8] >> (position & 7)) & 1);
        swap ^= bit;
        Field::conditional_swap(&mut x2, &mut x3, swap);
        Field::conditional_swap(&mut z2, &mut z3, swap);
        swap = bit;

        let a = x2.add(z2);
        let aa = a.square();
        let b = x2.sub(z2);
        let bb = b.square();
        let e = aa.sub(bb);
        let c = x3.add(z3);
        let d = x3.sub(z3);
        let da = d.multiply(a);
        let cb = c.multiply(b);
        x3 = da.add(cb).square();
        z3 = x1.multiply(da.sub(cb).square());
        x2 = aa.multiply(bb);
        z2 = e.multiply(aa.add(e.multiply_small(121_665)));
    }
    Field::conditional_swap(&mut x2, &mut x3, swap);
    Field::conditional_swap(&mut z2, &mut z3, swap);
    let shared = x2.multiply(z2.invert()).to_bytes();
    if constant_time_eq(&shared, &[0; 32]) {
        None
    } else {
        Some(shared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(text: &str) -> [u8; 32] {
        let bytes: Vec<u8> = text
            .as_bytes()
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
            .collect();
        bytes.try_into().unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn rfc_7748_diffie_hellman_vectors() {
        let alice_private =
            decode_hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let alice_public =
            decode_hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_private =
            decode_hex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let bob_public =
            decode_hex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let expected =
            decode_hex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        let base = {
            let mut value = [0_u8; 32];
            value[0] = 9;
            value
        };
        assert_eq!(
            hex(&x25519(&alice_private, &base).unwrap()),
            hex(&alice_public)
        );
        assert_eq!(hex(&x25519(&bob_private, &base).unwrap()), hex(&bob_public));
        assert_eq!(x25519(&alice_private, &bob_public).unwrap(), expected);
        assert_eq!(x25519(&bob_private, &alice_public).unwrap(), expected);
    }

    #[test]
    fn rfc_7748_single_iteration_vector() {
        let scalar = decode_hex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u = decode_hex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        let expected =
            decode_hex("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
        assert_eq!(x25519(&scalar, &u).unwrap(), expected);
    }

    #[test]
    fn low_order_public_key_is_rejected() {
        assert!(x25519(&[7; 32], &[0; 32]).is_none());
    }
}
