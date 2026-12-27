//! Reader for the data files that codegen packs for the tables decoded on first use.
//! The files are built with the crate, so a short read is a codegen bug and panics.

/// Little endian cursor, the counterpart of codegen's `Blob`.
pub struct Reader(pub &'static [u8]);

impl Reader {
    fn array<const N: usize>(&mut self) -> [u8; N] {
        let (head, tail) = self.0.split_first_chunk().expect("truncated data file");
        self.0 = tail;
        *head
    }

    pub fn u8(&mut self) -> u8 {
        u8::from_le_bytes(self.array())
    }

    pub fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.array())
    }

    pub fn i32(&mut self) -> i32 {
        i32::from_le_bytes(self.array())
    }

    pub fn f64(&mut self) -> f64 {
        f64::from_le_bytes(self.array())
    }

    pub fn pos(&mut self) -> [i32; 3] {
        std::array::from_fn(|_| self.i32())
    }

    fn len(&mut self) -> usize {
        u32::from_le_bytes(self.array()) as usize
    }

    pub fn bytes(&mut self) -> &'static [u8] {
        let len = self.len();
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        head
    }

    pub fn str(&mut self) -> &'static str {
        std::str::from_utf8(self.bytes()).expect("invalid string in data file")
    }

    /// Leaks the list: callers keep the decoded value in a static.
    pub fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> T) -> &'static [T] {
        let len = self.len();
        (0..len).map(|_| item(self)).collect::<Vec<_>>().leak()
    }
}
