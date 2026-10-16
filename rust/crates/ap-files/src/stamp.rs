//! What a GDT held when Apex last read or wrote it (C# `GdtStamp`): its content stamp (length and XXH3-128, from
//! `ap-gdt`) plus its last-write time. The hash decides; the time is kept only to explain a "nothing changed" answer
//! in a message, never compared, since a copy or a checkout can restore identical bytes with a new time.
//!
//! Reading for a stamp shares the file with everyone (read, write and delete) and never locks it: another program
//! saving the file at the same moment is never blocked by Apex looking at it. A file that gets shorter while it is
//! read is an error rather than a short stamp.

use std::fs::{File, OpenOptions};
use std::io::{self, Seek as _, SeekFrom};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::SystemTime;

use ap_gdt::stamp::Stamp;

/// `FILE_SHARE_READ`: other programs may read, but not write or delete.
pub(crate) const SHARE_READ: u32 = 0x1;
/// `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`: never in anyone's way.
pub(crate) const SHARE_ALL: u32 = 0x7;
/// `FILE_FLAG_SEQUENTIAL_SCAN`, as C# opens GDTs (`FileOptions.SequentialScan`).
pub(crate) const SEQUENTIAL_SCAN: u32 = 0x0800_0000;

/// The largest file C# can read into one array (`Array.MaxLength`); anything bigger is no GDT.
const MAX_LENGTH: u64 = 0x7FFF_FFC7;

/// A file's content and when it was last written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdtStamp {
    /// Length and content hash: what decides whether the file changed.
    pub content: Stamp,
    /// The file's last-write time, for messages only.
    pub last_write: SystemTime,
}

impl GdtStamp {
    /// The stamp of `bytes` written at `last_write`.
    #[must_use]
    pub fn of(bytes: &[u8], last_write: SystemTime) -> Self {
        Self { content: Stamp::of(bytes), last_write }
    }

    /// Same content: length and hash agree. Time is not compared.
    #[must_use]
    pub fn same_content(&self, other: &GdtStamp) -> bool {
        self.content == other.content
    }

    /// Reads the whole file (sharing with everyone, never locking) and stamps it. Returns the stamp and the bytes.
    ///
    /// # Errors
    /// The file can't be opened or read, is too large to be a GDT, or got shorter while it was being read.
    pub fn read(path: &Path) -> io::Result<(GdtStamp, Vec<u8>)> {
        let file = OpenOptions::new().read(true).share_mode(SHARE_ALL).custom_flags(SEQUENTIAL_SCAN).open(path)?;
        let bytes = read_all(&file)?;
        let stamp = GdtStamp::of(&bytes, file.metadata()?.modified()?);
        Ok((stamp, bytes))
    }
}

/// Reads an open file from its start: exactly the length it has when the read begins.
///
/// # Errors
/// The read fails, the file is larger than C# could hold, or it ends before that length.
pub(crate) fn read_all(file: &File) -> io::Result<Vec<u8>> {
    let mut file = file;
    file.seek(SeekFrom::Start(0))?;
    let length = file.metadata()?.len();
    if length > MAX_LENGTH {
        return Err(io::Error::other("The file is too large to be a GDT."));
    }
    read_exactly(&mut file, usize::try_from(length).map_err(io::Error::other)?)
}

/// Reads exactly `length` bytes from `source`.
///
/// # Errors
/// The read fails, or `source` ends before `length` bytes (the file got shorter while it was being read).
fn read_exactly(source: &mut impl io::Read, length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0u8; length];
    let mut read = 0;
    while read < bytes.len() {
        match source.read(&mut bytes[read..]) {
            Ok(0) => return Err(io::Error::other("The file got shorter while it was being read.")),
            Ok(n) => read += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_stamp_is_the_content_and_ignores_time() {
        let a = GdtStamp::of(b"{\r\n}\r\n", SystemTime::UNIX_EPOCH);
        let b = GdtStamp::of(b"{\r\n}\r\n", SystemTime::now());
        assert!(a.same_content(&b));
        assert_ne!(a, b);
        assert!(!a.same_content(&GdtStamp::of(b"{\n}\n", SystemTime::UNIX_EPOCH)));
    }

    #[test]
    fn reading_never_locks_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.gdt");
        fs::write(&path, b"{\r\n}\r\n").unwrap();
        // A writer that shares read and write: the stamp read still gets in, and the writer is never blocked by it.
        let writer = OpenOptions::new().read(true).write(true).share_mode(0x3).open(&path).unwrap();
        let reader = OpenOptions::new().read(true).share_mode(SHARE_ALL).open(&path).unwrap();
        let (stamp, bytes) = GdtStamp::read(&path).unwrap();
        assert_eq!(bytes, b"{\r\n}\r\n");
        assert_eq!(stamp.content, Stamp::of(b"{\r\n}\r\n"));
        // And while the stamp's own handle is open, others can still write and delete.
        drop((writer, reader));
        let file = OpenOptions::new().read(true).share_mode(SHARE_ALL).open(&path).unwrap();
        fs::write(&path, b"x").unwrap();
        fs::remove_file(&path).unwrap();
        drop(file);
    }

    #[test]
    fn ap_data_23_a_file_that_gets_shorter_mid_read_is_an_error() {
        let err = read_exactly(&mut io::Cursor::new(b"abc".to_vec()), 10).unwrap_err();
        assert!(err.to_string().contains("got shorter"), "{err}");
        assert_eq!(read_exactly(&mut io::Cursor::new(b"abc".to_vec()), 3).unwrap(), b"abc");
        assert!(read_exactly(&mut io::Cursor::new(Vec::new()), 1).is_err());
        assert_eq!(read_exactly(&mut io::Cursor::new(Vec::new()), 0).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn an_empty_file_reads_as_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.gdt");
        fs::write(&path, b"").unwrap();
        let (stamp, bytes) = GdtStamp::read(&path).unwrap();
        assert!(bytes.is_empty() && stamp.content.length == 0);
    }
}
