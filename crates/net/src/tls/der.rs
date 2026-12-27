#[derive(Clone, Copy)]
pub(crate) struct Element<'a> {
    pub(crate) tag: u8,
    pub(crate) content: &'a [u8],
    pub(crate) raw: &'a [u8],
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.position == self.data.len()
    }

    pub(crate) fn read_any(&mut self) -> Result<Element<'a>, String> {
        let start = self.position;
        let tag = *self
            .data
            .get(self.position)
            .ok_or_else(|| "truncated DER tag".to_string())?;
        self.position += 1;
        if tag & 0x1f == 0x1f {
            return Err("high-tag-number DER is unsupported".into());
        }
        let first_length = *self
            .data
            .get(self.position)
            .ok_or_else(|| "truncated DER length".to_string())?;
        self.position += 1;
        let length = if first_length & 0x80 == 0 {
            usize::from(first_length)
        } else {
            let count = usize::from(first_length & 0x7f);
            if count == 0 || count > 4 || self.position + count > self.data.len() {
                return Err("invalid DER length".into());
            }
            if self.data[self.position] == 0 {
                return Err("non-minimal DER length".into());
            }
            let mut length = 0_usize;
            for byte in &self.data[self.position..self.position + count] {
                length = length
                    .checked_mul(256)
                    .and_then(|value| value.checked_add(usize::from(*byte)))
                    .ok_or_else(|| "DER length overflow".to_string())?;
            }
            if length < 128 {
                return Err("non-minimal long-form DER length".into());
            }
            self.position += count;
            length
        };
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| "truncated DER element".to_string())?;
        let content = &self.data[self.position..end];
        self.position = end;
        Ok(Element {
            tag,
            content,
            raw: &self.data[start..end],
        })
    }

    pub(crate) fn read(&mut self, expected_tag: u8) -> Result<Element<'a>, String> {
        let element = self.read_any()?;
        if element.tag != expected_tag {
            return Err(format!(
                "unexpected DER tag 0x{:02x}, expected 0x{expected_tag:02x}",
                element.tag
            ));
        }
        Ok(element)
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        if self.is_empty() {
            Ok(())
        } else {
            Err("trailing DER data".into())
        }
    }
}

pub(crate) fn single_element(data: &[u8], tag: u8) -> Result<Element<'_>, String> {
    let mut reader = Reader::new(data);
    let element = reader.read(tag)?;
    reader.finish()?;
    Ok(element)
}

pub(crate) fn positive_integer(element: Element<'_>) -> Result<&[u8], String> {
    if element.tag != 2
        || element.content.is_empty()
        || element.content[0] & 0x80 != 0
        || (element.content.len() > 1 && element.content[0] == 0 && element.content[1] & 0x80 == 0)
    {
        return Err("invalid DER integer".into());
    }
    Ok(element.content)
}

pub(crate) fn integer_u64(element: Element<'_>) -> Result<u64, String> {
    let bytes = positive_integer(element)?;
    if bytes.len() > 9 || (bytes.len() == 9 && bytes[0] != 0) {
        return Err("DER integer is too large".into());
    }
    let mut value = 0_u64;
    for byte in bytes {
        value = value
            .checked_mul(256)
            .and_then(|value| value.checked_add(u64::from(*byte)))
            .ok_or_else(|| "DER integer overflow".to_string())?;
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_indefinite_non_minimal_and_truncated_der() {
        assert!(single_element(&[0x30, 0x80, 0, 0], 0x30).is_err());
        assert!(single_element(&[0x30, 0x81, 0x01, 0], 0x30).is_err());
        assert!(single_element(&[0x30, 0x82, 0x00, 0x01, 0], 0x30).is_err());
        assert!(single_element(&[0x30, 0x02, 0], 0x30).is_err());
    }

    #[test]
    fn integers_must_be_positive_and_minimal() {
        assert!(integer_u64(Element {
            tag: 2,
            content: &[0x80],
            raw: &[],
        })
        .is_err());
        assert!(integer_u64(Element {
            tag: 2,
            content: &[0, 1],
            raw: &[],
        })
        .is_err());
        assert_eq!(
            integer_u64(Element {
                tag: 2,
                content: &[0, 0x80],
                raw: &[],
            })
            .unwrap(),
            128
        );
    }
}
