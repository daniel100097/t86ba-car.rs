//! Text put together without a heap.

/// What does not fit is cut off.
pub struct Line {
    bytes: [u8; 64],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            bytes: [0; 64],
            len: 0,
        }
    }
}

impl Line {
    pub fn add(&mut self, text: &[u8]) -> &mut Self {
        let free = self.bytes.get_mut(self.len..).unwrap_or_default();
        for (to, from) in free.iter_mut().zip(text) {
            *to = *from;
            self.len += 1;
        }
        self
    }

    pub fn number(&mut self, value: u32) -> &mut Self {
        if value >= 10 {
            self.number(value / 10);
        }
        let digit = u8::try_from(value % 10).unwrap_or(0);
        self.add(&[b'0' + digit])
    }

    /// With a leading zero below ten.
    pub fn two(&mut self, value: u32) -> &mut Self {
        if value < 10 {
            self.add(b"0");
        }
        self.number(value)
    }

    pub fn bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }
}

/// Printable ASCII of up to 32 characters: a network, an address or a version.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name([u8; 32]);

impl Name {
    pub fn new(text: &[u8]) -> Option<Self> {
        if text.is_empty() || !text.iter().all(|b| (b' '..=b'~').contains(b)) {
            return None;
        }
        let mut name = Self::default();
        name.0.get_mut(..text.len())?.copy_from_slice(text);
        Some(name)
    }

    pub fn bytes(&self) -> &[u8] {
        self.0.split(|&b| b == 0).next().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_grow_up_to_their_size() {
        let mut line = Line::default();
        line.add(b"a ").two(7).add(b" ").number(4_294_967_295);
        assert_eq!(line.bytes(), b"a 07 4294967295");
        line.add(&[b'x'; 100]);
        assert_eq!(line.bytes().len(), 64);
        line.add(b"y");
        assert_eq!(line.bytes().last(), Some(&b'x'));
    }

    #[test]
    fn names_are_short_and_printable() {
        assert!(Name::new(b"").is_none());
        assert!(Name::new(b"tab\t").is_none());
        assert!(Name::new(&[b'a'; 33]).is_none());
        assert_eq!(Name::new(&[b'a'; 32]).unwrap().bytes(), [b'a'; 32]);
        assert_eq!(Name::new(b"a b").unwrap().bytes(), b"a b");
    }
}
