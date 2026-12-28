//! The small part of the protobuf encoding that Android Auto messages use.
use crate::{Result, bad, number};

#[derive(Default)]
pub struct Out(pub Vec<u8>);

impl Out {
    pub fn new() -> Self {
        Self::default()
    }

    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(number::low(v) | 0x80);
            v >>= 7;
        }
        self.0.push(number::low(v));
    }

    /// Negative int32 and enum values are sign extended to 64 bits.
    #[must_use]
    pub fn int(mut self, field: u32, value: i64) -> Self {
        self.varint(u64::from(field) << 3);
        self.varint(value.cast_unsigned());
        self
    }

    #[must_use]
    pub fn bytes(mut self, field: u32, value: impl AsRef<[u8]>) -> Self {
        let value = value.as_ref();
        self.varint(u64::from(field) << 3 | 2);
        self.varint(number::size(value.len()).into());
        self.0.extend_from_slice(value);
        self
    }

    #[must_use]
    pub fn message(self, field: u32, value: Self) -> Self {
        self.bytes(field, value.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

/// Iterates over the fields of one message. Fixed-size fields are skipped.
pub struct Fields<'a>(pub &'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Result<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first().ok_or_else(|| bad("short varint"))?;
            self.0 = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        Err(bad("long varint"))
    }

    fn take(&mut self, n: u64) -> Result<&'a [u8]> {
        let n = usize::try_from(n).map_err(|_| bad("protobuf length"))?;
        let (value, rest) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| bad("protobuf length"))?;
        self.0 = rest;
        Ok(value)
    }

    fn field(&mut self) -> Result<Option<(u64, Value<'a>)>> {
        while !self.0.is_empty() {
            let key = self.varint()?;
            let value = match key & 7 {
                0 => Value::Int(self.varint()?),
                2 => {
                    let n = self.varint()?;
                    Value::Bytes(self.take(n)?)
                }
                1 | 5 => {
                    self.take(if key & 7 == 1 { 8 } else { 4 })?;
                    continue;
                }
                _ => return Err(bad("protobuf wire type")),
            };
            return Ok(Some((key >> 3, value)));
        }
        Ok(None)
    }

    fn find(message: &'a [u8], wanted: u64, int: bool) -> Result<Option<Value<'a>>> {
        let mut fields = Fields(message);
        let mut found = None;
        while let Some((field, value)) = fields.field()? {
            if field == wanted && matches!(value, Value::Int(_)) == int {
                found = Some(value);
            }
        }
        Ok(found)
    }
}

/// The last value of an integer field, as protobuf prescribes for duplicates.
pub fn int(message: &[u8], field: u64) -> Result<Option<i64>> {
    Ok(match Fields::find(message, field, true)? {
        Some(Value::Int(v)) => Some(v.cast_signed()),
        _ => None,
    })
}

pub fn bytes(message: &[u8], field: u64) -> Result<Option<&[u8]>> {
    Ok(match Fields::find(message, field, false)? {
        Some(Value::Bytes(v)) => Some(v),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_last_value_wins() {
        let m = Out::new()
            .int(1, 150)
            .int(2, -3)
            .message(3, Out::new().bytes(1, "abc"))
            .int(1, 7);
        assert_eq!(m.0[..3], [0x08, 0x96, 0x01]);
        assert_eq!(int(&m.0, 1).unwrap(), Some(7));
        assert_eq!(int(&m.0, 2).unwrap(), Some(-3));
        assert_eq!(int(&m.0, 9).unwrap(), None);
        // Asking with the wrong wire type finds nothing instead of failing.
        assert_eq!(int(&m.0, 3).unwrap(), None);
        let inner = bytes(&m.0, 3).unwrap().unwrap();
        assert_eq!(bytes(inner, 1).unwrap(), Some(&b"abc"[..]));
    }

    #[test]
    fn malformed_messages_are_errors() {
        for m in [
            &[0x08][..],
            &[0x0a, 5, 1],
            &[0x0b],
            &[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f],
            &[0xff; 11],
            &[0x09, 1, 2],
        ] {
            assert!(int(m, 1).is_err(), "{m:x?}");
        }
        assert_eq!(int(&[0x0d, 1, 2, 3, 4, 0x08, 1], 1).unwrap(), Some(1));
    }
}
