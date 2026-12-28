//! Input hash: size + mtime + partial SHA-256. Cache
//! entries are keyed by it, and moved sources are relinked by its content
//! part (size + partial SHA).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{PcmError, io_err};

/// Bytes hashed at the start, middle and end of the file.
pub const PARTIAL_CHUNK: u64 = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InputHash {
    pub size: u64,
    /// Modification time in ns since the Unix epoch (0 if unavailable).
    pub mtime_ns: i128,
    /// SHA-256 (hex) of the size plus the first, middle and last
    /// [`PARTIAL_CHUNK`] bytes (the whole file if it is small).
    pub partial_sha256: String,
}

impl InputHash {
    pub fn of(path: &Path) -> Result<Self, PcmError> {
        let mut f = File::open(path).map_err(io_err(path))?;
        let meta = f.metadata().map_err(io_err(path))?;
        let size = meta.len();
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i128);
        let mut h = Sha256::new();
        h.update(size.to_le_bytes());
        let mut buf = vec![0u8; PARTIAL_CHUNK as usize];
        let offsets: Vec<u64> = if size <= 3 * PARTIAL_CHUNK {
            vec![0]
        } else {
            vec![0, size / 2 - PARTIAL_CHUNK / 2, size - PARTIAL_CHUNK]
        };
        for off in offsets {
            f.seek(SeekFrom::Start(off)).map_err(io_err(path))?;
            let want = if size <= 3 * PARTIAL_CHUNK {
                size
            } else {
                PARTIAL_CHUNK
            };
            let mut left = want;
            while left > 0 {
                let n = (left as usize).min(buf.len());
                f.read_exact(&mut buf[..n]).map_err(io_err(path))?;
                h.update(&buf[..n]);
                left -= n as u64;
            }
        }
        Ok(Self {
            size,
            mtime_ns,
            partial_sha256: hex::encode(h.finalize()),
        })
    }

    /// Cache key: 24 hex digits over all three components.
    pub fn key(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.size.to_le_bytes());
        h.update(self.mtime_ns.to_le_bytes());
        h.update(self.partial_sha256.as_bytes());
        hex::encode(&h.finalize()[..12])
    }

    /// Same content (ignores mtime): used to relink moved sources.
    pub fn same_content(&self, other: &InputHash) -> bool {
        self.size == other.size && self.partial_sha256 == other.partial_sha256
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_and_large_files() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a.bin");
        std::fs::write(&a, b"hello").unwrap();
        let ha = InputHash::of(&a).unwrap();
        assert_eq!(ha.size, 5);
        assert_eq!(ha.key().len(), 24);
        assert_eq!(InputHash::of(&a).unwrap(), ha);

        // A large file: a change in the middle chunk changes the hash, a
        // change between the sampled chunks does not (by design).
        let big = tmp.path().join("big.bin");
        let mut data = vec![0u8; (5 * PARTIAL_CHUNK) as usize];
        std::fs::write(&big, &data).unwrap();
        let h0 = InputHash::of(&big).unwrap();
        data[(PARTIAL_CHUNK + 10) as usize] = 1;
        std::fs::write(&big, &data).unwrap();
        assert!(InputHash::of(&big).unwrap().same_content(&h0));
        let mid = data.len() / 2;
        data[mid] = 1;
        std::fs::write(&big, &data).unwrap();
        assert!(!InputHash::of(&big).unwrap().same_content(&h0));
    }
}
