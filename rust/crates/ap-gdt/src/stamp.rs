//! What a GDT held when Apex last read or wrote it: length and an XXH3-128 content hash (as C#'s `XxHash128`).
//! The hash decides; time is kept by `ap-files` for messages only, never compared (a checkout can restore identical
//! bytes with a new time).

/// A file's content identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub length: u64,
    pub hash: u128,
}

impl Stamp {
    pub fn of(bytes: &[u8]) -> Stamp {
        Stamp { length: bytes.len() as u64, hash: xxhash_rust::xxh3::xxh3_128(bytes) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_bytes_same_stamp() {
        assert_eq!(Stamp::of(b"{\r\n}\r\n"), Stamp::of(b"{\r\n}\r\n"));
        assert_ne!(Stamp::of(b"{\r\n}\r\n"), Stamp::of(b"{\n}\n"));
    }
}
