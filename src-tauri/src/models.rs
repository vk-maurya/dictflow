//! Model catalog: every downloadable STT model DictFlow ships, for both engines.
//!
//! Mirrors SpeakType's `AIModel.availableModels` (names, speed/accuracy scores,
//! RAM guidance). Supports whisper.cpp `ggml` binaries and sherpa-onnx int8
//! Parakeet transducer bundles on both Windows and macOS.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Whisper,
    Parakeet,
}

impl EngineKind {
    pub fn label(self) -> &'static str {
        match self {
            EngineKind::Whisper => "Whisper",
            EngineKind::Parakeet => "Parakeet",
        }
    }
}

/// One downloadable file belonging to a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelFile {
    /// File name on disk (and last URL path segment).
    pub name: String,
    /// Full download URL, pinned to an upstream commit revision.
    pub url: String,
    /// Exact size in bytes from the upstream file list. Enforced while
    /// downloading (overflow and underflow are rejected) and checked by
    /// `is_downloaded`.
    pub expected_bytes: u64,
    /// Expected SHA-256 (lowercase hex). Verified while streaming and before
    /// an existing copy is trusted. `None` means exact-size verification only.
    pub sha256: Option<String>,
}

impl ModelFile {
    /// Cheap on-disk validity check (no hashing): the file exists and has
    /// exactly the pinned byte count. A zero-byte, truncated, or stale file
    /// is reported as not downloaded so the UI offers a clean re-download.
    pub fn is_complete_at(&self, path: &Path) -> bool {
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.len() == self.expected_bytes)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub name: String,
    pub engine: EngineKind,
    /// e.g. "English-only" or "25 languages".
    pub languages: String,
    pub size_label: String,
    /// 0–10, higher is faster (mirrors SpeakType scoring).
    pub speed: f64,
    /// 0–10, higher is more accurate.
    pub accuracy: f64,
    /// One-line spotlight tag ("Best all-rounder", "Fastest", …).
    pub essence: String,
    pub min_ram_gb: u64,
    pub files: Vec<ModelFile>,
}

impl ModelEntry {
    /// Directory holding this model's files: `<data>/models/<id>/`.
    ///
    /// (Whisper ids match the ggml variant — `base.en` → `ggml-base.en.bin` —
    /// so installs from DictFlow v0.1 keep working.)
    pub fn dir(&self, data_dir: &Path) -> PathBuf {
        data_dir.join("models").join(&self.id)
    }

    /// True only when every file exists with its exact pinned byte count.
    /// Cheap enough for status/model-list calls (no hashing). A truncated or
    /// zero-byte leftover is reported as not downloaded so the UI offers a
    /// clean re-download; `download_model` verifies SHA-256 (when the file
    /// pins one) before trusting an existing same-size copy and re-fetches it
    /// if the hash does not match.
    pub fn is_downloaded(&self, data_dir: &Path) -> bool {
        let dir = self.dir(data_dir);
        self.files.iter().all(|f| f.is_complete_at(&dir.join(&f.name)))
    }

    /// Convenience for single-file (Whisper) models.
    pub fn single_path(&self, data_dir: &Path) -> Option<PathBuf> {
        if self.files.len() == 1 {
            Some(self.dir(data_dir).join(&self.files[0].name))
        } else {
            None
        }
    }
}

/// Shared speed/accuracy/essence metadata for catalog entries.
struct CatalogMeta<'a> {
    speed: f64,
    accuracy: f64,
    essence: &'a str,
}

// Every upstream revision below is a full 40-char commit SHA, and every size
// and SHA-256 was measured from the files served at that revision (HF API
// `/tree/<rev>` + a real download hashed with SHA-256). Bumping a model means
// re-pinning the revision and re-measuring bytes + hash together.
const WHISPER_REPO: &str = "ggerganov/whisper.cpp";
const WHISPER_REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

/// True for a full lowercase 40-char commit SHA. Moving refs such as `main`,
/// tags, or short SHAs are rejected so a catalog URL can never track a branch.
fn is_commit_sha(revision: &str) -> bool {
    revision.len() == 40
        && revision
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Canonical HuggingFace URL for `name` at a pinned commit revision.
fn pinned_hf_url(repo: &str, revision: &str, name: &str) -> String {
    assert!(
        is_commit_sha(revision),
        "model URL must pin a full commit SHA, got `{revision}`"
    );
    format!("https://huggingface.co/{repo}/resolve/{revision}/{name}")
}

fn whisper(
    id: &str,
    name: &str,
    size_label: &str,
    expected_bytes: u64,
    expected_sha256: &str,
    english_only: bool,
    meta: CatalogMeta<'_>,
) -> ModelEntry {
    let file_name = format!("ggml-{id}.bin");
    ModelEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        engine: EngineKind::Whisper,
        languages: if english_only { "English-only".to_owned() } else { "Multilingual".to_owned() },
        size_label: size_label.to_owned(),
        speed: meta.speed,
        accuracy: meta.accuracy,
        essence: meta.essence.to_owned(),
        min_ram_gb: if expected_bytes > 300_000_000 {
            8
        } else if expected_bytes > 100_000_000 {
            4
        } else {
            2
        },
        files: vec![ModelFile {
            name: file_name.clone(),
            url: pinned_hf_url(WHISPER_REPO, WHISPER_REVISION, &file_name),
            expected_bytes,
            sha256: Some(expected_sha256.to_owned()),
        }],
    }
}

/// One Parakeet (sherpa-onnx) bundle: repo + pinned revision + per-file
/// (name, exact bytes, sha256) in download order.
struct ParakeetRepo<'a> {
    repo: &'a str,
    revision: &'a str,
    files: [(&'a str, u64, &'a str); 4],
}

fn parakeet(
    id: &str,
    name: &str,
    source: ParakeetRepo<'_>,
    languages: &str,
    size_label: &str,
    meta: CatalogMeta<'_>,
) -> ModelEntry {
    ModelEntry {
        id: id.to_owned(),
        name: name.to_owned(),
        engine: EngineKind::Parakeet,
        languages: languages.to_owned(),
        size_label: size_label.to_owned(),
        speed: meta.speed,
        accuracy: meta.accuracy,
        essence: meta.essence.to_owned(),
        min_ram_gb: 4,
        files: source
            .files
            .into_iter()
            .map(|(file_name, bytes, sha256)| ModelFile {
                name: file_name.to_owned(),
                url: pinned_hf_url(source.repo, source.revision, file_name),
                expected_bytes: bytes,
                sha256: Some(sha256.to_owned()),
            })
            .collect(),
    }
}

/// Full catalog, best default first.
pub fn catalog() -> Vec<ModelEntry> {
    let m = |speed: f64, accuracy: f64, essence: &'static str| CatalogMeta {
        speed,
        accuracy,
        essence,
    };
    vec![
        parakeet(
            "parakeet-ultra",
            "Parakeet Ultra 0.6B",
            ParakeetRepo {
                repo: "mldecode/parakeet-ultra-onnx-int8",
                revision: "3282a6e32885b431c1543d58c7710e6e3412eac0",
                files: [
                    (
                        "encoder.int8.onnx",
                        611_879_344,
                        "181382735a719c75076d13658dc4418de4b566aef39935ca0f8f55da16928f4e",
                    ),
                    (
                        "decoder.int8.onnx",
                        12_257_685,
                        "0ba8ace2de04bb2d9a6b20ed2d67138c23df4a385f268438df0ff200502de77a",
                    ),
                    (
                        "joiner.int8.onnx",
                        5_281_747,
                        "20ae4350c2484ba607d94f08ef25ae3ead762d8aaf70753758ffcc504e255ebb",
                    ),
                    (
                        "tokens.txt",
                        93_939,
                        "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
                    ),
                ],
            },
            "25 languages",
            "~630 MB",
            m(9.5, 9.6, "Most accurate"),
        ),
        parakeet(
            "parakeet-v3",
            "Parakeet TDT 0.6B v3",
            ParakeetRepo {
                repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
                revision: "1b9656b62082e659d631466eedad15e7fa75b2e0",
                files: [
                    (
                        "encoder.int8.onnx",
                        653_312_901,
                        "75746d7d8c3c386eb12e4a853f97bc821c577f2635aba078777ed3466c5dfd2f",
                    ),
                    (
                        "decoder.int8.onnx",
                        11_845_274,
                        "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
                    ),
                    (
                        "joiner.int8.onnx",
                        6_355_277,
                        "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
                    ),
                    (
                        "tokens.txt",
                        93_939,
                        "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
                    ),
                ],
            },
            "25 languages",
            "~672 MB",
            m(9.7, 9.2, "Best all-rounder"),
        ),
        parakeet(
            "parakeet-v2",
            "Parakeet TDT 0.6B v2",
            ParakeetRepo {
                repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
                revision: "c71fb9dd741f3f98f5149db796c59affd29341f3",
                files: [
                    (
                        "encoder.int8.onnx",
                        652_282_309,
                        "928beda4b0aeebed5f577a60d7047a798228073fc3d32782ed3e7526f5760353",
                    ),
                    (
                        "decoder.int8.onnx",
                        7_257_753,
                        "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
                    ),
                    (
                        "joiner.int8.onnx",
                        1_739_080,
                        "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
                    ),
                    (
                        "tokens.txt",
                        9_384,
                        "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
                    ),
                ],
            },
            "English-only",
            "~661 MB",
            m(9.8, 9.1, "Fastest English"),
        ),
        whisper(
            "small.en",
            "Whisper Small",
            "~488 MB",
            487_614_201,
            "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
            true,
            m(8.0, 8.5, "Reliable"),
        ),
        whisper(
            "base.en",
            "Whisper Base",
            "~148 MB",
            147_964_211,
            "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
            true,
            m(9.0, 7.5, "Fast & light"),
        ),
        whisper(
            "tiny.en",
            "Whisper Tiny",
            "~78 MB",
            77_704_715,
            "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
            true,
            m(9.5, 6.0, "Featherweight"),
        ),
        whisper(
            "small",
            "Whisper Small Multi",
            "~488 MB",
            487_601_967,
            "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
            false,
            m(7.8, 8.5, "Multilingual"),
        ),
    ]
}

pub fn find(id: &str) -> Option<ModelEntry> {
    catalog().into_iter().find(|m| m.id == id)
}

/// Default model for fresh installs: in-process (no sidecar needed),
/// multilingual, best accuracy-per-MB in the catalog.
pub fn default_model_id() -> String {
    "parakeet-v3".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn catalog_has_both_engines_with_files() {
        let all = catalog();
        assert!(all.iter().any(|m| m.engine == EngineKind::Parakeet));
        assert!(all.iter().any(|m| m.engine == EngineKind::Whisper));
        for m in &all {
            assert!(!m.files.is_empty(), "model {} has no files", m.id);
            assert!(!m.files.iter().any(|f| f.url.is_empty()));
        }
        let whisper = find("base.en").expect("base.en in catalog");
        assert_eq!(
            whisper
                .single_path(Path::new("C:\\data"))
                .expect("single-file model")
                .file_name()
                .unwrap(),
            "ggml-base.en.bin"
        );
    }

    #[test]
    fn default_model_is_parakeet() {
        let id = default_model_id();
        let entry = find(&id).expect("default model in catalog");
        assert_eq!(entry.engine, EngineKind::Parakeet);
    }

    #[test]
    fn every_file_url_is_pinned_to_a_commit_sha() {
        for m in catalog() {
            for f in &m.files {
                let after_resolve = f
                    .url
                    .split_once("/resolve/")
                    .unwrap_or_else(|| panic!("{} url missing /resolve/: {}", m.id, f.url))
                    .1;
                let (revision, path) = after_resolve
                    .split_once('/')
                    .unwrap_or_else(|| panic!("{} url missing path: {}", m.id, f.url));
                assert!(
                    is_commit_sha(revision),
                    "{} ({}) must pin a full commit SHA, got `{revision}`",
                    m.id,
                    f.name
                );
                assert_ne!(revision, "main");
                assert_eq!(path, f.name, "{} url path must end in the file name", m.id);
            }
        }
    }

    #[test]
    fn every_file_pins_exact_bytes_and_sha256() {
        for m in catalog() {
            for f in &m.files {
                assert!(f.expected_bytes > 0, "{} ({}) has zero size", m.id, f.name);
                let sha = f
                    .sha256
                    .as_deref()
                    .unwrap_or_else(|| panic!("{} ({}) has no sha256", m.id, f.name));
                assert_eq!(sha.len(), 64, "{} ({}) sha256 must be 64 hex chars", m.id, f.name);
                assert!(
                    sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                    "{} ({}) sha256 must be lowercase hex",
                    m.id,
                    f.name
                );
            }
        }
    }

    #[test]
    fn commit_sha_validation_rejects_moving_refs() {
        assert!(is_commit_sha("5359861c739e955e79d9a303bcbc70fb988958b1"));
        assert!(!is_commit_sha("main"));
        assert!(!is_commit_sha(""));
        assert!(!is_commit_sha("5359861"));
        assert!(!is_commit_sha("5359861C739E955E79D9A303BCBC70FB988958B1"));
        assert!(!is_commit_sha("5359861c739e955e79d9a303bcbc70fb988958b1x"));
    }

    #[test]
    fn pinned_hf_url_builds_resolve_path() {
        let rev = "5359861c739e955e79d9a303bcbc70fb988958b1";
        assert_eq!(
            pinned_hf_url("ggerganov/whisper.cpp", rev, "ggml-base.en.bin"),
            format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/{rev}/ggml-base.en.bin")
        );
    }

    #[test]
    #[should_panic(expected = "full commit SHA")]
    fn pinned_hf_url_rejects_main_branch() {
        let _ = pinned_hf_url("ggerganov/whisper.cpp", "main", "ggml-base.en.bin");
    }

    #[test]
    fn is_downloaded_requires_exact_size() {
        let data_dir = std::env::temp_dir().join(format!(
            "dictflow-models-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let entry = ModelEntry {
            id: "unit-test-model".to_owned(),
            name: "Unit Test".to_owned(),
            engine: EngineKind::Whisper,
            languages: "English-only".to_owned(),
            size_label: "1 B".to_owned(),
            speed: 1.0,
            accuracy: 1.0,
            essence: "test".to_owned(),
            min_ram_gb: 1,
            files: vec![ModelFile {
                name: "weights.bin".to_owned(),
                url: pinned_hf_url(
                    "example/repo",
                    "5359861c739e955e79d9a303bcbc70fb988958b1",
                    "weights.bin",
                ),
                expected_bytes: 3,
                sha256: Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned()),
            }],
        };
        let dir = entry.dir(&data_dir);
        let path = dir.join("weights.bin");

        assert!(!entry.is_downloaded(&data_dir), "missing file is not downloaded");

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert!(!entry.is_downloaded(&data_dir), "zero-byte file must not count as downloaded");

        std::fs::write(&path, b"ab").unwrap();
        assert!(!entry.is_downloaded(&data_dir), "truncated file must not count as downloaded");

        std::fs::write(&path, b"abcd").unwrap();
        assert!(!entry.is_downloaded(&data_dir), "oversized file must not count as downloaded");

        std::fs::write(&path, b"abc").unwrap();
        assert!(entry.is_downloaded(&data_dir), "exact-size file counts as downloaded");

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
