/// Little endian writer for the data files that `lodatium-data` reads with its `blob::Reader`.
#[derive(Default)]
pub struct Blob(pub Vec<u8>);

impl Blob {
    pub fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    pub fn u16(&mut self, value: u16) {
        self.0.extend(value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.0.extend(value.to_le_bytes());
    }

    pub fn f64(&mut self, value: f64) {
        self.0.extend(value.to_le_bytes());
    }

    /// The length of a list, byte slice or string, ahead of its content.
    pub fn len(&mut self, len: usize) {
        let len = u32::try_from(len).expect("list too long for a data file");
        self.0.extend(len.to_le_bytes());
    }

    pub fn bytes(&mut self, bytes: &[u8]) {
        self.len(bytes.len());
        self.0.extend(bytes);
    }

    pub fn str(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }
}
