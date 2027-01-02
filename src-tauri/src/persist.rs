//! Durable JSON persistence: atomic writes with a `.bak` of the previous file,
//! and recovery when a file is unreadable.
//!
//! Every `*.json` store in the data dir (settings, history, dictionary, stats)
//! goes through [`write_atomic`]. The new bytes are written to a sibling
//! `<file>.tmp`, flushed with `sync_all`, then renamed over the destination
//! (`std::fs::rename` uses `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` on Windows
//! and an atomic swap on Unix), so a crash or full disk can only leave the old
//! complete file or the new complete file — never a truncated one. Before the
//! swap the previous file is copied to `<file>.bak` (best effort).
//!
//! On load, [`load_with_backup`] parses the primary file; if it cannot be
//! parsed it is renamed aside as `<file>.corrupt-<ts>` and `<file>.bak` is
//! tried instead. The damaged file is never deleted and the caller gets a
//! human-readable notice to show the user.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn sibling(path: &Path, suffix: &str) -> Option<PathBuf> {
    let name = path.file_name()?;
    let mut new_name = OsString::from(name);
    new_name.push(suffix);
    Some(path.with_file_name(new_name))
}

/// Write `bytes` to `path` atomically, keeping the previous contents in
/// `<path>.bak`. Creates missing parent directories.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has no file name",
        ));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = sibling(path, ".tmp").expect("path has a file name");
    let result = (|| -> io::Result<()> {
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        if path.is_file() {
            if let Err(e) = copy_to_backup(path) {
                // A missing backup must not block saving the new data.
                log::warn!("backup for {} failed: {e}", path.display());
            }
        }
        std::fs::rename(&tmp, path)?;
        sync_parent(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Copy `path` to `<path>.bak` via a temp file + rename, so the backup is
/// never a half-copied file either.
fn copy_to_backup(path: &Path) -> io::Result<()> {
    let bak = sibling(path, ".bak").expect("path has a file name");
    let bak_tmp = sibling(path, ".bak.tmp").expect("path has a file name");
    if let Err(e) = std::fs::copy(path, &bak_tmp) {
        let _ = std::fs::remove_file(&bak_tmp);
        return Err(e);
    }
    if let Ok(f) = std::fs::File::open(&bak_tmp) {
        let _ = f.sync_all();
    }
    if let Err(e) = std::fs::rename(&bak_tmp, &bak) {
        let _ = std::fs::remove_file(&bak_tmp);
        return Err(e);
    }
    Ok(())
}

/// Flush the directory entry too on Unix so the rename survives power loss.
#[cfg(unix)]
fn sync_parent(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent(_dir: &Path) {}

fn backup_path(path: &Path) -> Option<PathBuf> {
    sibling(path, ".bak")
}

fn read_backup(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(backup_path(path)?).ok()
}

/// Rename an unreadable file aside as `<file>.corrupt-<unix-secs>`.
fn quarantine(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut dest = path.with_file_name(format!("{name}.corrupt-{ts}"));
    let mut n = 1;
    while dest.exists() {
        dest = path.with_file_name(format!("{name}.corrupt-{ts}-{n}"));
        n += 1;
    }
    match std::fs::rename(path, &dest) {
        Ok(()) => Some(dest),
        Err(e) => {
            log::warn!("could not move {} aside: {e}", path.display());
            None
        }
    }
}

/// Read `path` and parse it with `parse`.
///
/// - Primary parses → `(Some(value), None)`.
/// - Primary exists but is unreadable/corrupt → it is renamed aside to
///   `<file>.corrupt-<ts>` and `<file>.bak` is tried. If the backup parses, the
///   primary is repaired from it so future saves keep backing up good data.
/// - Primary missing → `<file>.bak` is tried (restores after a previous
///   recovery or a crash between filesystem operations).
///
/// The second return value is a user-facing notice when data had to be
/// recovered or could not be read; corrupt data is never silently discarded.
pub(crate) fn load_with_backup<T>(
    path: &Path,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> (Option<T>, Option<String>) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match std::fs::read(path) {
        Ok(bytes) => {
            if let Some(value) = parse(&bytes) {
                return (Some(value), None);
            }
            let kept = match quarantine(path) {
                Some(q) => q.display().to_string(),
                None => "a separate file (could not rename it)".to_owned(),
            };
            log::warn!("{name} could not be read; damaged copy kept as {kept}");
            match read_backup(path).and_then(|bak| parse(&bak).map(|v| (v, bak))) {
                Some((value, bak_bytes)) => {
                    let _ = write_atomic(path, &bak_bytes);
                    (
                        Some(value),
                        Some(format!(
                            "{name} was damaged and has been restored from its backup. \
                             The damaged copy was kept as {kept}."
                        )),
                    )
                }
                None => (
                    None,
                    Some(format!(
                        "{name} was damaged and no usable backup was found. \
                         The damaged copy was kept as {kept}."
                    )),
                ),
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            match read_backup(path).and_then(|bak| parse(&bak).map(|v| (v, bak))) {
                Some((value, bak_bytes)) => {
                    let _ = write_atomic(path, &bak_bytes);
                    (
                        Some(value),
                        Some(format!(
                            "{name} was missing and has been restored from its backup."
                        )),
                    )
                }
                None => (None, None),
            }
        }
        Err(e) => {
            log::warn!("could not read {name}: {e}");
            (None, Some(format!("Could not read {name}: {e}.")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dictflow-persist-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn parse_json(bytes: &[u8]) -> Option<Value> {
        serde_json::from_slice(bytes).ok()
    }

    fn corrupt_files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".corrupt-"))
            .collect()
    }

    #[test]
    fn write_atomic_round_trip_replaces_existing_and_keeps_backup() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("data.json");
        write_atomic(&path, br#"{"v":1}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"v":1}"#);
        assert!(!dir.join("data.json.bak").exists(), "no backup on first write");
        assert!(!dir.join("data.json.tmp").exists(), "temp file must be gone");

        // Second write replaces the existing file (Windows rename overwrites).
        write_atomic(&path, br#"{"v":2}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"v":2}"#);
        assert_eq!(
            std::fs::read(dir.join("data.json.bak")).unwrap(),
            br#"{"v":1}"#,
            "previous contents are kept as .bak"
        );
        assert!(!dir.join("data.json.tmp").exists());
        assert!(!dir.join("data.json.bak.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_creates_missing_parent_dirs() {
        let dir = temp_dir("mkdir");
        let path = dir.join("nested").join("deeper").join("file.json");
        write_atomic(&path, b"{}").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_primary_falls_back_to_backup_and_quarantines() {
        let dir = temp_dir("fallback");
        let path = dir.join("data.json");
        write_atomic(&path, br#"{"v":1}"#).unwrap();
        write_atomic(&path, br#"{"v":2}"#).unwrap(); // .bak now holds v1
        std::fs::write(&path, b"{ truncated").unwrap();

        let (value, notice) = load_with_backup(&path, parse_json);
        assert_eq!(value, Some(json!({"v": 1})), "recovers the backup");
        let notice = notice.expect("recovery must be reported");
        assert!(notice.contains("data.json"), "{notice}");
        assert!(notice.contains("restored"), "{notice}");
        assert_eq!(corrupt_files(&dir).len(), 1, "damaged file kept aside");
        assert!(!path.with_extension("corrupt").exists());

        // Primary was repaired from the backup, so the next save backs up good data.
        let repaired: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(repaired, json!({"v": 1}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_primary_without_backup_is_kept_aside() {
        let dir = temp_dir("nobak");
        let path = dir.join("data.json");
        std::fs::write(&path, b"not json at all").unwrap();

        let (value, notice) = load_with_backup(&path, parse_json);
        assert!(value.is_none());
        let notice = notice.expect("damage must be reported");
        assert!(notice.contains("data.json"), "{notice}");
        assert!(notice.contains("no usable backup"), "{notice}");
        let kept = corrupt_files(&dir);
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read(dir.join(&kept[0])).unwrap(),
            b"not json at all",
            "damaged bytes are preserved"
        );
        assert!(!path.exists(), "primary was renamed aside");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_backup_too_still_keeps_the_damaged_file() {
        let dir = temp_dir("bothbad");
        let path = dir.join("data.json");
        write_atomic(&path, br#"{"v":1}"#).unwrap();
        write_atomic(&path, br#"{"v":2}"#).unwrap();
        std::fs::write(&path, b"{ bad").unwrap();
        std::fs::write(dir.join("data.json.bak"), b"also bad").unwrap();

        let (value, notice) = load_with_backup(&path, parse_json);
        assert!(value.is_none());
        assert!(notice.unwrap().contains("no usable backup"));
        assert_eq!(corrupt_files(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_primary_restores_from_backup() {
        let dir = temp_dir("missing");
        let path = dir.join("data.json");
        write_atomic(&path, br#"{"v":1}"#).unwrap();
        write_atomic(&path, br#"{"v":2}"#).unwrap();
        std::fs::remove_file(&path).unwrap();

        let (value, notice) = load_with_backup(&path, parse_json);
        assert_eq!(value, Some(json!({"v": 1})));
        assert!(notice.unwrap().contains("restored from its backup"));
        assert!(path.is_file(), "primary is recreated");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn absent_file_is_not_an_error() {
        let dir = temp_dir("absent");
        let path = dir.join("never-written.json");
        let (value, notice) = load_with_backup(&path, parse_json);
        assert!(value.is_none());
        assert!(notice.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
