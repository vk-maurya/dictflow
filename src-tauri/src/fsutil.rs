//! Small filesystem helpers shared by model downloads and model verification.

use std::io::Read as _;
use std::path::Path;

use sha2::{Digest, Sha256};

/// SHA-256 of a file as lowercase hex.
pub(crate) fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(e) => return Err(e),
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// True when `path` is a regular file with exactly `expected_bytes` bytes and
/// a SHA-256 that matches `expected_sha256`.
pub(crate) fn file_matches(path: &Path, expected_bytes: u64, expected_sha256: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != expected_bytes {
        return false;
    }
    sha256_file(path).is_ok_and(|digest| digest == expected_sha256)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_size_and_sha256_together() {
        let path = std::env::temp_dir().join(format!(
            "dictflow-hash-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"abc").unwrap();
        assert!(file_matches(
            &path,
            3,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        ));
        assert!(!file_matches(&path, 4, ""));
        assert!(!file_matches(&path, 3, "bad"));
        let _ = std::fs::remove_file(path);
    }
}
