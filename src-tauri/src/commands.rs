//! Tauri IPC commands shared by Windows and macOS.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager, State};

use crate::audio::{
    default_input_name, resolve_capture_device, start_recording, stop_and_save_wav,
};
use crate::devices;
use crate::dictation::{last_text, spawn_record_ticker};
use crate::engine::{polish_cfg, resolve_binary};
use crate::fsutil::file_matches;
use crate::hotkey::{
    apply_hotkey_registration, apply_utility_shortcuts, hotkey_vks, set_fn_mode,
    validate_refine_key, validate_utility_key,
};
use crate::models::{self, EngineKind};
use crate::onboarding;
use crate::overlay;
use crate::paste::{paste_target_for, paste_text, remember_paste_target};
use crate::polish;
use crate::settings::{
    active_speech_engine_label, active_speech_id, active_speech_name, active_speech_ready,
    active_speech_source, is_online_audio, normalize_talk_key, truncate, HistoryItem, ModelStatus,
    Settings, Status,
};
use crate::shortcuts;
use crate::state::AppState;
use crate::stats::UsageStats;
use crate::text;
use crate::text_models;
use crate::tray::{apply_overlay_visibility, begin_overlay_drag, drag_overlay_by, end_overlay_drag};

#[tauri::command]
pub(crate) fn get_status(state: State<'_, Mutex<AppState>>) -> Status {
    let s = state.lock().unwrap();
    let engine = models::find(&s.settings.model_id)
        .map(|m| m.engine)
        .unwrap_or(EngineKind::Whisper);
    Status {
        recording: s.recording,
        model_id: s.settings.model_id.clone(),
        engine,
        engine_label: active_speech_engine_label(&s.settings),
        model_loaded: models::find(&s.settings.model_id)
            .is_some_and(|m| m.is_downloaded(&s.data_dir)),
        whisper_binary: resolve_binary(&s.data_dir).map(|p| p.display().to_string()),
        data_dir: s.data_dir.display().to_string(),
        audio_device: resolve_capture_device(s.settings.audio_device.as_deref())
            .ok()
            .map(|c| c.name)
            .or_else(default_input_name),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        recommended_model: onboarding::recommended_model_id().to_owned(),
        transcribing: s.transcribing,
        refining: s.refining,
        speech_source: active_speech_source(&s.settings).to_owned(),
        speech_model: active_speech_id(&s.settings),
        speech_model_name: active_speech_name(&s.settings),
        speech_ready: active_speech_ready(&s.settings, &s.data_dir),
    }
}

#[tauri::command]
pub(crate) fn get_models(state: State<'_, Mutex<AppState>>) -> Vec<ModelStatus> {
    let s = state.lock().unwrap();
    models::catalog()
        .into_iter()
        .map(|entry| {
            let id = entry.id.clone();
            ModelStatus {
                downloaded: entry.is_downloaded(&s.data_dir),
                active: !is_online_audio(&s.settings) && id == s.settings.model_id,
                downloading: s.downloading.contains_key(&id),
                entry,
            }
        })
        .collect()
}

#[tauri::command]
pub(crate) fn get_text_model(state: State<'_, Mutex<AppState>>) -> text_models::TextModelStatus {
    let s = state.lock().unwrap();
    text_models::status(
        &s.data_dir,
        s.downloading.contains_key(text_models::S1_ID),
        s.settings.llm_backend == "s1_mini" && s.settings.llm_enabled,
    )
}

#[tauri::command]
pub(crate) fn select_model(
    state: State<'_, Mutex<AppState>>,
    id: String,
) -> Result<String, String> {
    let entry = models::find(&id).ok_or_else(|| format!("unknown model: {id}"))?;
    let mut s = state.lock().unwrap();
    s.settings.model_id = id.clone();
    // Catalog "Use" means this local model — leave the online API.
    s.settings.audio_backend = "local".to_owned();
    s.save_settings();
    // Warm up Parakeet in the background so the first dictation doesn't pay
    // the model-load cost (mirrors SpeakType's warmUp).
    if entry.engine == EngineKind::Parakeet && entry.is_downloaded(&s.data_dir) {
        s.transcriber.preload(&id);
    }
    Ok(format!("selected {}", entry.name))
}

#[derive(Debug, Clone, Serialize)]
struct DownloadProgress {
    model_id: String,
    file: String,
    received: u64,
    total: Option<u64>,
}

async fn wait_for_cancel(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Timeouts for every downloaded file (model weights, S1-mini files, runtime).
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_READ_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Lower bound for the overall per-file budget (small files, and fallback
/// when the pinned size is unknown).
const DOWNLOAD_MIN_TOTAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Slow-but-steady floor used to scale the overall budget with file size:
/// 128 KiB/s (~1 Mbps). A 653 MB encoder gets ~83 min of transfer time at
/// this rate instead of being killed by a fixed 15-minute cap.
const DOWNLOAD_SLOW_FLOOR_BYTES_PER_SEC: u64 = 128 * 1024;
/// Startup/teardown slack added on top of the transfer allowance.
const DOWNLOAD_TOTAL_GRACE: Duration = Duration::from_secs(5 * 60);
/// Hard safety ceiling so a wedged transfer cannot hold the download slot
/// forever even when the pinned size is huge.
const DOWNLOAD_MAX_TOTAL_TIMEOUT: Duration = Duration::from_secs(4 * 60 * 60);
/// Redirect hops allowed for one download (HuggingFace: cache host, then CDN;
/// GitHub: release host, then asset CDN).
const DOWNLOAD_MAX_REDIRECTS: usize = 5;
const DOWNLOAD_PROGRESS_STEP: u64 = 256 * 1024;

/// Overall time budget for one file of `expected_bytes`.
///
/// Scales with the pinned size so a large model (the default Parakeet encoder
/// is ~653 MB) still finishes on a slow connection: grace + size at a
/// 128 KiB/s floor, floored at 15 min and capped at 4 h. `None` (size unknown
/// before the request) returns `None`: the connect and read-idle timeouts
/// still bound a stalled transfer.
fn download_total_timeout(expected_bytes: Option<u64>) -> Option<Duration> {
    let bytes = expected_bytes?;
    let transfer_secs = bytes.div_ceil(DOWNLOAD_SLOW_FLOOR_BYTES_PER_SEC);
    let scaled = DOWNLOAD_TOTAL_GRACE.saturating_add(Duration::from_secs(transfer_secs));
    Some(scaled.clamp(
        DOWNLOAD_MIN_TOTAL_TIMEOUT,
        DOWNLOAD_MAX_TOTAL_TIMEOUT,
    ))
}

/// Human-readable duration for timeout error messages ("88 min", "2 h", "45 s").
fn describe_timeout(limit: Duration) -> String {
    let secs = limit.as_secs();
    if secs >= 3600 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 {
            format!("{hours} h")
        } else {
            format!("{hours} h {mins} min")
        }
    } else if secs >= 60 {
        let mins = secs / 60;
        if secs.is_multiple_of(60) {
            format!("{mins} min")
        } else {
            format!("{mins} min {} s", secs % 60)
        }
    } else if secs == 0 {
        format!("{} ms", limit.as_millis())
    } else {
        format!("{secs} s")
    }
}

/// Whether a redirect from `initial_host` to `next` may be followed.
///
/// Only HTTPS is allowed (no downgrade), and only the upstream host itself or
/// its known CDN suffix: `huggingface.co` → `*.huggingface.co` / `*.hf.co`
/// (HuggingFace serves cached non-LFS files from the same host and LFS files
/// from `*.hf.co`), `github.com` → `*.githubusercontent.com` (release assets).
/// Any other host is refused so a redirect cannot swap the payload onto an
/// arbitrary server.
fn redirect_allowed(initial_host: &str, next: &reqwest::Url) -> bool {
    if next.scheme() != "https" {
        return false;
    }
    let Some(host) = next.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    if host == initial_host {
        return true;
    }
    match initial_host {
        "huggingface.co" => {
            host == "hf.co" || host.ends_with(".hf.co") || host.ends_with(".huggingface.co")
        }
        "github.com" => host.ends_with(".githubusercontent.com"),
        _ => false,
    }
}

/// HTTP client for one pinned download URL: HTTPS-only, bounded connect, read
/// idle and total time, and a redirect policy restricted to the upstream CDN.
fn download_client(url: &str) -> Result<reqwest::Client, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("download URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("download URL must use https".to_owned());
    }
    let initial_host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > DOWNLOAD_MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        if redirect_allowed(&initial_host, attempt.url()) {
            attempt.follow()
        } else {
            let host = attempt
                .url()
                .host_str()
                .unwrap_or("unknown host")
                .to_owned();
            attempt.error(format!("refused redirect to {host}"))
        }
    });
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(DOWNLOAD_CONNECT_TIMEOUT)
        .read_timeout(DOWNLOAD_READ_IDLE_TIMEOUT)
        .redirect(policy)
        .build()
        .map_err(|e| format!("download client: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerifyError {
    /// The stream sent more bytes than the pinned size.
    Overflow { expected: u64, got: u64 },
    /// The stream ended before reaching the pinned size.
    Incomplete { expected: u64, got: u64 },
    /// The SHA-256 of the received bytes differs from the pinned value.
    ChecksumMismatch,
}

/// Incremental SHA-256 + exact-size checker for one download stream.
///
/// Chunks are hashed only after the size cap accepts them, so a stream that
/// would cross the pinned byte count is rejected on the first offending chunk
/// (before anything beyond `expected_bytes` is written or hashed). The pinned
/// size is exact, with no slack: byte counts in the catalog are measured from
/// the upstream file at its pinned revision.
struct StreamVerify {
    expected_bytes: Option<u64>,
    received: u64,
    hash: Sha256,
}

impl StreamVerify {
    fn new(expected_bytes: Option<u64>) -> Self {
        Self {
            expected_bytes,
            received: 0,
            hash: Sha256::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<(), VerifyError> {
        let next = self.received.saturating_add(chunk.len() as u64);
        if let Some(expected) = self.expected_bytes {
            if next > expected {
                return Err(VerifyError::Overflow {
                    expected,
                    got: next,
                });
            }
        }
        self.hash.update(chunk);
        self.received = next;
        Ok(())
    }

    /// Finalize the stream: the byte count must equal `expected_bytes` (when
    /// pinned) and the SHA-256 must equal `expected_sha256` (when pinned).
    fn finish(self, expected_sha256: Option<&str>) -> Result<u64, VerifyError> {
        if let Some(expected) = self.expected_bytes {
            if self.received != expected {
                return Err(VerifyError::Incomplete {
                    expected,
                    got: self.received,
                });
            }
        }
        if let Some(expected) = expected_sha256 {
            let actual = format!("{:x}", self.hash.finalize());
            if actual != expected {
                return Err(VerifyError::ChecksumMismatch);
            }
        }
        Ok(self.received)
    }
}

fn verify_error_message(file: &str, err: VerifyError) -> String {
    match err {
        VerifyError::Overflow { expected, got } => format!(
            "{file} exceeded its pinned size: expected {expected} bytes, server sent at least {got}"
        ),
        VerifyError::Incomplete { expected, got } => {
            format!("{file} is incomplete: expected {expected} bytes, got {got}")
        }
        VerifyError::ChecksumMismatch => format!("{file} failed checksum verification"),
    }
}

/// Streams a file into a `.part` file while hashing and counting chunks.
/// It has no knowledge of where the bytes come from, so tests can drive it
/// with any byte source; `download_stream` is the HTTP source.
///
/// Dropping a `VerifiedPart` that was not committed closes the handle and
/// deletes the `.part` file, so a cancelled, timed-out, or failed download
/// can never leave a partial file behind or touch the final destination.
struct VerifiedPart<'a> {
    file: &'a str,
    dest: &'a Path,
    part: std::path::PathBuf,
    out: Option<tokio::fs::File>,
    verify: StreamVerify,
    committed: bool,
}

impl<'a> VerifiedPart<'a> {
    async fn create(
        file: &'a str,
        dest: &'a Path,
        expected_bytes: Option<u64>,
    ) -> Result<Self, String> {
        let part = dest.with_extension("part");
        // A leftover `.part` from a crashed run is never resumed or trusted.
        let _ = std::fs::remove_file(&part);
        let out = tokio::fs::File::create(&part)
            .await
            .map_err(|e| format!("create {}: {e}", part.display()))?;
        Ok(Self {
            file,
            dest,
            part,
            out: Some(out),
            verify: StreamVerify::new(expected_bytes),
            committed: false,
        })
    }

    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), String> {
        use tokio::io::AsyncWriteExt as _;
        self.verify
            .push(chunk)
            .map_err(|e| verify_error_message(self.file, e))?;
        self.out
            .as_mut()
            .ok_or_else(|| "download already finished".to_owned())?
            .write_all(chunk)
            .await
            .map_err(|e| format!("write {}: {e}", self.file))
    }

    /// Flush, verify the final size + SHA-256, and move `.part` into place.
    /// On any failure the `.part` file is removed (by `Drop`) and `dest` is
    /// left untouched.
    async fn commit(mut self, expected_sha256: Option<&str>) -> Result<u64, String> {
        use tokio::io::AsyncWriteExt as _;
        if let Some(out) = self.out.as_mut() {
            if let Err(e) = out.flush().await {
                return Err(format!("flush {}: {e}", self.file));
            }
        }
        // Close the handle before renaming (Windows requires it).
        self.out = None;
        let verify = std::mem::replace(&mut self.verify, StreamVerify::new(None));
        let received = verify
            .finish(expected_sha256)
            .map_err(|e| verify_error_message(self.file, e))?;
        if self.dest.exists() {
            std::fs::remove_file(self.dest)
                .map_err(|e| format!("replace {}: {e}", self.file))?;
        }
        std::fs::rename(&self.part, self.dest)
            .map_err(|e| format!("install {}: {e}", self.file))?;
        self.committed = true;
        Ok(received)
    }
}

impl Drop for VerifiedPart<'_> {
    fn drop(&mut self) {
        // Close the handle first: Windows refuses to delete an open file.
        self.out = None;
        if !self.committed {
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

/// Outcome of the source-driven part of a download (before commit).
#[derive(Debug)]
enum SourceOutcome {
    Done,
    Cancelled,
}

/// Drive the cancel -> stage -> timeout -> verify -> commit state machine.
///
/// Cancellation is checked before the source starts and between chunks (and
/// while waiting for headers / the next chunk in `download_stream`). On
/// cancel, source error, verification failure, or overall `total_timeout`,
/// the `.part` file is deleted (via `VerifiedPart::drop`) and `dest` is never
/// touched. `total_timeout` of `None` relies on the connect + read-idle
/// timeouts alone.
///
/// `source` takes ownership of the staged file and hands it back on success:
/// `download_stream` is the HTTP source, and tests pass a plain byte source.
async fn stage_download<'a, 'c, F, Fut>(
    file: &'a str,
    dest: &'a Path,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    total_timeout: Option<Duration>,
    cancel: &'c AtomicBool,
    source: F,
) -> Result<u64, String>
where
    F: FnOnce(VerifiedPart<'a>, &'c AtomicBool) -> Fut,
    Fut: std::future::Future<Output = Result<(VerifiedPart<'a>, SourceOutcome), String>>,
{
    if cancel.load(Ordering::Relaxed) {
        return Err("download cancelled".to_owned());
    }
    let destination = VerifiedPart::create(file, dest, expected_bytes).await?;
    let staged = async {
        let (destination, outcome) = source(destination, cancel).await?;
        match outcome {
            SourceOutcome::Done => Ok::<VerifiedPart<'a>, String>(destination),
            SourceOutcome::Cancelled => Err("download cancelled".to_owned()),
        }
    };
    let destination = match total_timeout {
        Some(limit) => match tokio::time::timeout(limit, staged).await {
            Ok(result) => result?,
            Err(_) => {
                // `timeout` dropped the future (and with it the staged file,
                // whose `Drop` deletes the `.part` file).
                return Err(format!(
                    "download {file} timed out after {} (no resume support — please retry on a faster connection)",
                    describe_timeout(limit)
                ));
            }
        },
        None => staged.await?,
    };
    destination.commit(expected_sha256).await
}

async fn download_stream<'a>(
    app: &tauri::AppHandle,
    model_id: &str,
    url: &str,
    mut destination: VerifiedPart<'a>,
    cancel: &AtomicBool,
) -> Result<(VerifiedPart<'a>, SourceOutcome), String> {
    let file = destination.file;
    let expected_bytes = destination.verify.expected_bytes;
    let client = download_client(url)?;
    let resp = tokio::select! {
        result = client.get(url).send() => result.map_err(|e| format!("download {file}: {e}"))?,
        _ = wait_for_cancel(cancel) => return Ok((destination, SourceOutcome::Cancelled)),
    };
    if !resp.status().is_success() {
        return Err(format!(
            "download failed for {file}: HTTP {}",
            resp.status()
        ));
    }
    // A declared Content-Length that disagrees with the pinned size means the
    // server is about to send the wrong payload: refuse before writing a byte.
    if let (Some(expected), Some(declared)) = (expected_bytes, resp.content_length()) {
        if declared != expected {
            return Err(verify_error_message(
                file,
                if declared > expected {
                    VerifyError::Overflow {
                        expected,
                        got: declared,
                    }
                } else {
                    VerifyError::Incomplete {
                        expected,
                        got: declared,
                    }
                },
            ));
        }
    }
    let total = expected_bytes.or(resp.content_length());
    let mut last_emit = 0u64;
    use futures_util::StreamExt as _;
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            chunk = stream.next() => chunk,
            _ = wait_for_cancel(cancel) => return Ok((destination, SourceOutcome::Cancelled)),
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(|e| format!("download {file}: {e}"))?;
        destination.write_chunk(&chunk).await?;
        if destination.verify.received.saturating_sub(last_emit) >= DOWNLOAD_PROGRESS_STEP {
            last_emit = destination.verify.received;
            let _ = app.emit(
                crate::events::DOWNLOAD_PROGRESS,
                DownloadProgress {
                    model_id: model_id.to_owned(),
                    file: file.to_owned(),
                    received: destination.verify.received,
                    total,
                },
            );
        }
    }
    Ok((destination, SourceOutcome::Done))
}

/// Single verified streaming download: HTTPS-only with CDN-restricted
/// redirects, connect / read-idle timeouts, a size-scaled overall timeout
/// (`download_total_timeout`), exact size when pinned, SHA-256 while
/// streaming, `.part` staging, `.part` deleted on any error, cancel, or
/// timeout, and rename to `dest` only after verification passes.
async fn download_verified(
    app: &tauri::AppHandle,
    model_id: &str,
    url: &str,
    dest: &Path,
    expected_bytes: Option<u64>,
    expected_sha256: Option<&str>,
    cancel: &AtomicBool,
) -> Result<u64, String> {
    let file = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download")
        .to_owned();
    stage_download(
        &file,
        dest,
        expected_bytes,
        expected_sha256,
        download_total_timeout(expected_bytes),
        cancel,
        |destination, cancel| async move {
            download_stream(app, model_id, url, destination, cancel).await
        },
    )
    .await
}

/// Sidecar marker left after DictFlow verified a model file: a small text
/// file holding the pinned byte count and SHA-256 (or a `size-only` tag for
/// a hash-less entry). It lets `download_model` trust an already-verified
/// file on retry without re-hashing hundreds of MB. A marker that does not
/// match the current pins exactly is ignored, and `is_downloaded` never
/// relies on it (it stays size-only).
fn integrity_marker_path(dest: &Path) -> std::path::PathBuf {
    dest.with_extension("verified")
}

/// Expected marker contents for a file pin: `<bytes> <sha256>` when a hash
/// is pinned, or `<bytes> size-only` when only the size can be verified.
fn integrity_marker_value(expected_bytes: u64, expected_sha256: Option<&str>) -> String {
    match expected_sha256 {
        Some(sha) => format!("{expected_bytes} {sha}"),
        None => format!("{expected_bytes} size-only"),
    }
}

fn has_integrity_marker(dest: &Path, expected_bytes: u64, expected_sha256: Option<&str>) -> bool {
    std::fs::read_to_string(integrity_marker_path(dest))
        .map(|v| v.trim() == integrity_marker_value(expected_bytes, expected_sha256))
        .unwrap_or(false)
}

fn write_integrity_marker(
    dest: &Path,
    expected_bytes: u64,
    expected_sha256: Option<&str>,
) -> Result<(), String> {
    std::fs::write(
        integrity_marker_path(dest),
        integrity_marker_value(expected_bytes, expected_sha256),
    )
    .map_err(|e| format!("write verification marker: {e}"))
}

/// Whether an existing on-disk model file can be kept instead of fetched
/// again, given its catalog pin:
///
/// - missing, wrong size, zero-byte, or oversized -> refetch;
/// - exact size + pinned SHA-256: a matching verified marker is enough;
///   otherwise hash the file (`verify`), and keep it only if the hash matches;
/// - exact size + `sha256: None`: keep only with our own marker from a
///   verified download (a foreign same-size file is never trusted).
///
/// `verify` is injected so the decision is unit-testable without touching
/// the disk; `download_model` passes `file_matches` (run on a blocking
/// thread for large files).
fn keep_existing_file(
    path: &Path,
    expected_bytes: u64,
    expected_sha256: Option<&str>,
    verify: impl FnOnce() -> bool,
) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() != expected_bytes {
        return false;
    }
    if has_integrity_marker(path, expected_bytes, expected_sha256) {
        return true;
    }
    match expected_sha256 {
        Some(_) => verify(),
        None => false,
    }
}


fn extract_runtime(archive: &Path, data_dir: &Path) -> Result<(), String> {
    let target = text_models::runtime_dir(data_dir);
    let temp = target.with_extension("installing");
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).map_err(|e| format!("create runtime directory: {e}"))?;
    let status = std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(&temp)
        .status()
        .map_err(|e| format!("extract llama.cpp runtime: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&temp);
        return Err(format!("runtime extraction failed with {status}"));
    }
    let nested = temp.join(text_models::LLAMA_DIR_NAME);
    let source = if nested.is_dir() {
        nested
    } else {
        temp.clone()
    };
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = source.join("llama-server");
        if bin.is_file() {
            let mut permissions = std::fs::metadata(&bin)
                .map_err(|e| e.to_string())?
                .permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&bin, permissions).map_err(|e| e.to_string())?;
        }
    }
    #[cfg(target_os = "windows")]
    let extracted_binary = source.join("llama-server.exe");
    #[cfg(not(target_os = "windows"))]
    let extracted_binary = source.join("llama-server");
    if !extracted_binary.is_file() {
        let _ = std::fs::remove_dir_all(&temp);
        return Err("downloaded runtime does not contain llama-server".to_owned());
    }
    let _ = std::fs::remove_dir_all(&target);
    if source == temp {
        std::fs::rename(&temp, &target).map_err(|e| format!("install runtime: {e}"))
    } else {
        std::fs::rename(&source, &target).map_err(|e| format!("install runtime: {e}"))?;
        let _ = std::fs::remove_dir_all(&temp);
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn download_text_model(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
    let (data_dir, cancel) = {
        let mut s = state.lock().unwrap();
        if s.downloading.contains_key(text_models::S1_ID) {
            return Err("S1-mini download is already in progress".to_owned());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        s.downloading
            .insert(text_models::S1_ID.to_owned(), cancel.clone());
        (s.data_dir.clone(), cancel)
    };
    let result = async {
        let model_dir = text_models::model_dir(&data_dir);
        std::fs::create_dir_all(&model_dir).map_err(|e| e.to_string())?;
        let existing_model = text_models::model_path(&data_dir);
        let model_valid = if text_models::valid_model_size(&data_dir) {
            let path = existing_model.clone();
            tokio::task::spawn_blocking(move || {
                file_matches(&path, text_models::S1_BYTES, text_models::S1_SHA256)
            })
            .await
            .map_err(|e| format!("model verification task failed: {e}"))?
        } else {
            false
        };
        if cancel.load(Ordering::Relaxed) {
            return Err("download cancelled".to_owned());
        }
        if !model_valid {
            let _ = std::fs::remove_file(&existing_model);
            download_verified(
                &app,
                text_models::S1_ID,
                text_models::S1_URL,
                &text_models::model_path(&data_dir),
                Some(text_models::S1_BYTES),
                Some(text_models::S1_SHA256),
                &cancel,
            )
            .await?;
        }
        for (name, url, bytes, sha) in [
            (
                "LICENSE",
                text_models::S1_LICENSE_URL,
                12_033,
                text_models::S1_LICENSE_SHA256,
            ),
            (
                "NOTICE",
                text_models::S1_NOTICE_URL,
                507,
                text_models::S1_NOTICE_SHA256,
            ),
        ] {
            if cancel.load(Ordering::Relaxed) {
                return Err("download cancelled".to_owned());
            }
            let dest = model_dir.join(name);
            if !file_matches(&dest, bytes, sha) {
                download_verified(
                    &app,
                    text_models::S1_ID,
                    url,
                    &dest,
                    Some(bytes),
                    Some(sha),
                    &cancel,
                )
                .await?;
            }
        }
        if !text_models::runtime_ready(&data_dir) {
            let spec = text_models::runtime_archive()?;
            let downloads = data_dir.join("downloads");
            std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
            let archive = downloads.join(spec.file_name);
            download_verified(
                &app,
                text_models::S1_ID,
                spec.url,
                &archive,
                Some(spec.expected_bytes),
                Some(spec.sha256),
                &cancel,
            )
            .await?;
            let archive_for_extract = archive.clone();
            let dir_for_extract = data_dir.clone();
            if cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(&archive);
                return Err("download cancelled".to_owned());
            }
            tokio::task::spawn_blocking(move || {
                extract_runtime(&archive_for_extract, &dir_for_extract)
            })
            .await
            .map_err(|e| format!("runtime extraction task failed: {e}"))??;
            std::fs::write(
                text_models::runtime_dir(&data_dir).join(".archive-sha256"),
                spec.sha256,
            )
            .map_err(|e| format!("write runtime verification marker: {e}"))?;
            let _ = std::fs::remove_file(archive);
            if cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_dir_all(text_models::runtime_dir(&data_dir));
                return Err("download cancelled".to_owned());
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("download cancelled".to_owned());
        }
        Ok::<(), String>(())
    }
    .await;
    state.lock().unwrap().downloading.remove(text_models::S1_ID);
    if result.is_ok() {
        let _ = app.emit(
            crate::events::DOWNLOAD_PROGRESS,
            DownloadProgress {
                model_id: text_models::S1_ID.to_owned(),
                file: "done".to_owned(),
                received: 1,
                total: Some(1),
            },
        );
    }
    result.map(|_| format!("installed {}", text_models::S1_NAME))
}

#[tauri::command]
pub(crate) fn delete_text_model(state: State<'_, Mutex<AppState>>) -> Result<String, String> {
    let (runtime, model_dir, runtime_dir) = {
        let mut s = state.lock().unwrap();
        if s.downloading.contains_key(text_models::S1_ID) {
            return Err("cancel the S1-mini download before removing it".to_owned());
        }
        if s.transcribing {
            return Err("wait for the current dictation to finish".to_owned());
        }
        if s.settings.llm_backend == "s1_mini" {
            s.settings.llm_enabled = false;
            s.save_settings();
        }
        (
            s.s1_runtime.clone(),
            text_models::model_dir(&s.data_dir),
            text_models::runtime_dir(&s.data_dir),
        )
    };
    runtime.shutdown();
    if model_dir.exists() {
        std::fs::remove_dir_all(&model_dir).map_err(|e| e.to_string())?;
    }
    if runtime_dir.exists() {
        std::fs::remove_dir_all(&runtime_dir).map_err(|e| e.to_string())?;
    }
    Ok("removed S1-mini and its local runtime".to_owned())
}

#[tauri::command]
pub(crate) async fn download_model(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
    id: String,
) -> Result<String, String> {
    let entry = models::find(&id).ok_or_else(|| format!("unknown model: {id}"))?;
    let (data_dir, transcriber, cancel) = {
        let mut s = state.lock().unwrap();
        if s.downloading.contains_key(&id) {
            return Err("download already in progress".to_owned());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        s.downloading.insert(id.clone(), cancel.clone());
        (s.data_dir.clone(), s.transcriber.clone(), cancel)
    };

    let result = async {
        let dir = entry.dir(&data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut downloaded_mb = 0u64;
        for file in &entry.files {
            if cancel.load(Ordering::Relaxed) {
                return Err("download cancelled".to_owned());
            }
            let dest = dir.join(&file.name);
            // Keep an existing file only when it is verified: exact pinned
            // size plus a matching SHA-256 when the catalog pins one (a
            // verified marker from an earlier run short-circuits re-hashing),
            // or (for a size-only entry) our own integrity marker. Truncated,
            // oversized, zero-byte, hash-less on-disk, or modified leftovers
            // are removed and fetched again.
            let keep = if file.is_complete_at(&dest) {
                let path = dest.clone();
                let sha = file.sha256.clone();
                let bytes = file.expected_bytes;
                let sha_for_hash = sha.clone();
                tokio::task::spawn_blocking(move || {
                    keep_existing_file(&path, bytes, sha.as_deref(), || {
                        sha_for_hash
                            .as_deref()
                            .is_some_and(|expected| file_matches(&path, bytes, expected))
                    })
                })
                .await
                .map_err(|e| format!("model verification task failed: {e}"))?
            } else {
                false
            };
            if keep {
                // Backfill a marker for files verified before markers existed
                // so a later retry does not hash them again.
                if !has_integrity_marker(&dest, file.expected_bytes, file.sha256.as_deref()) {
                    let _ = write_integrity_marker(
                        &dest,
                        file.expected_bytes,
                        file.sha256.as_deref(),
                    );
                }
                downloaded_mb += file.expected_bytes / 1_000_000;
                continue;
            }
            if dest.exists() {
                std::fs::remove_file(&dest)
                    .map_err(|e| format!("remove invalid {}: {e}", file.name))?;
            }
            let _ = std::fs::remove_file(integrity_marker_path(&dest));
            let _ = app.emit(crate::events::DOWNLOAD, format!("downloading {}…", file.name));
            let received = download_verified(
                &app,
                &id,
                &file.url,
                &dest,
                Some(file.expected_bytes),
                file.sha256.as_deref(),
                &cancel,
            )
            .await?;
            write_integrity_marker(&dest, file.expected_bytes, file.sha256.as_deref())?;
            downloaded_mb += received / 1_000_000;
        }
        if !entry.is_downloaded(&data_dir) {
            return Err(format!("{} failed verification", entry.name));
        }
        Ok::<u64, String>(downloaded_mb)
    }
    .await;

    {
        let mut s = state.lock().unwrap();
        s.downloading.remove(&id);
    }

    match result {
        Ok(mb) => {
            if entry.engine == EngineKind::Parakeet {
                transcriber.preload(&id);
            }
            let _ = app.emit(
                crate::events::DOWNLOAD_PROGRESS,
                DownloadProgress {
                    model_id: id.clone(),
                    file: "done".to_owned(),
                    received: 1,
                    total: Some(1),
                },
            );
            Ok(format!("downloaded {} ({mb} MB)", entry.name))
        }
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub(crate) fn cancel_download(
    state: State<'_, Mutex<AppState>>,
    id: String,
) -> Result<String, String> {
    let s = state.lock().unwrap();
    let flag = s
        .downloading
        .get(&id)
        .ok_or_else(|| "no download in progress for that model".to_owned())?;
    flag.store(true, Ordering::Relaxed);
    Ok(format!("cancelling {id}"))
}

/// Best-effort removal of a history item's audio file (SpeakType deletes the
/// backing audio on item delete / clear-all so recordings don't leak on disk).
pub(crate) fn remove_audio_file(audio_path: &Option<String>) {
    if let Some(p) = audio_path {
        let path = Path::new(p);
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[tauri::command]
pub(crate) fn get_history(state: State<'_, Mutex<AppState>>) -> Vec<HistoryItem> {
    state.lock().unwrap().history.clone()
}

#[tauri::command]
pub(crate) fn get_stats(state: State<'_, Mutex<AppState>>) -> UsageStats {
    state.lock().unwrap().stats.clone()
}

#[tauri::command]
pub(crate) fn delete_history_item(
    state: State<'_, Mutex<AppState>>,
    index: usize,
) -> Result<(), String> {
    let mut s = state.lock().unwrap();
    if index >= s.history.len() {
        return Err("history item not found".to_owned());
    }
    let item = s.history.remove(index);
    remove_audio_file(&item.audio_path);
    s.save_history();
    Ok(())
}

#[tauri::command]
pub(crate) fn clear_history(state: State<'_, Mutex<AppState>>) {
    let mut s = state.lock().unwrap();
    for item in &s.history {
        remove_audio_file(&item.audio_path);
    }
    s.history.clear();
    s.save_history();
}

/// Strict shape for a recording file name handed back to the webview: a plain
/// basename ending in `.wav` (SEC-08). A path separator, drive, `..`, NUL, or
/// anything outside `[A-Za-z0-9._-]` is rejected before any filesystem access.
pub(crate) fn valid_audio_file_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || !name.ends_with(".wav") {
        return false;
    }
    let stem = &name[..name.len() - 4];
    if stem.is_empty() || stem == "." || stem == ".." {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && name.matches('.').count() == 1
}

/// The file-name component of a stored history audio path, if it is a plain
/// `.wav` file name. Used as a best-effort allow-list for playback.
pub(crate) fn history_audio_name(audio_path: &str) -> Option<String> {
    let p = Path::new(audio_path);
    let name = p.file_name()?.to_str()?.to_owned();
    valid_audio_file_name(&name).then_some(name)
}

/// Read a recording back for in-app playback. Takes only a file *name* and
/// resolves it inside the recordings dir — never an arbitrary path.
#[tauri::command]
pub(crate) fn read_audio_file(
    state: State<'_, Mutex<AppState>>,
    name: String,
) -> Result<Vec<u8>, String> {
    if !valid_audio_file_name(&name) {
        return Err("invalid file name".to_owned());
    }
    let s = state.lock().unwrap();
    // Best-effort allow-list: the name must belong to a history item's audio
    // path. Only enforced when the history actually records audio paths, so a
    // fresh/corrupt history file cannot lock the user out of playback; the
    // strict name pattern above is the hard guard either way.
    let mut allow_list_known = false;
    let mut in_history = false;
    for h in &s.history {
        if let Some(n) = h.audio_path.as_deref().and_then(history_audio_name) {
            allow_list_known = true;
            if n == name {
                in_history = true;
                break;
            }
        }
    }
    if allow_list_known && !in_history {
        return Err("audio file not found".to_owned());
    }
    let path = s.data_dir.join("recordings").join(&name);
    if !path.is_file() {
        return Err("audio file not found".to_owned());
    }
    std::fs::read(&path).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn get_dictionary(state: State<'_, Mutex<AppState>>) -> Vec<text::DictionaryEntry> {
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    text::sort_dictionary(&mut entries);
    entries
}

/// Monotonic-ish unique id for dictionary entries (nanos since epoch).
pub(crate) fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

#[tauri::command]
pub(crate) fn add_dictionary_entry(
    state: State<'_, Mutex<AppState>>,
    trigger: String,
    replacement: String,
    whole_word: Option<bool>,
    kind: Option<String>,
) -> Result<Vec<text::DictionaryEntry>, String> {
    let trigger = trigger.trim().to_owned();
    if trigger.is_empty() {
        return Err("say-what-you-hear (trigger) must not be empty".to_owned());
    }
    let kind = match kind.as_deref() {
        Some("snippet") => "snippet",
        _ => "vocab",
    }
    .to_owned();
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    let mut entry = text::DictionaryEntry::new(new_id("d"), trigger, replacement);
    entry.whole_word = whole_word.unwrap_or(true);
    entry.kind = kind;
    entries.insert(0, entry);
    text::sort_dictionary(&mut entries);
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(entries)
}

#[tauri::command]
pub(crate) fn set_dictionary_enabled(
    state: State<'_, Mutex<AppState>>,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    entries
        .iter_mut()
        .find(|e| e.id == id)
        .ok_or_else(|| "entry not found".to_owned())?
        .enabled = enabled;
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) fn delete_dictionary_entry(
    state: State<'_, Mutex<AppState>>,
    id: String,
) -> Result<(), String> {
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    let before = entries.len();
    entries.retain(|e| e.id != id);
    if entries.len() == before {
        return Err("entry not found".to_owned());
    }
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) fn star_dictionary_entry(
    state: State<'_, Mutex<AppState>>,
    id: String,
    starred: bool,
) -> Result<Vec<text::DictionaryEntry>, String> {
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    entries
        .iter_mut()
        .find(|e| e.id == id)
        .ok_or_else(|| "entry not found".to_owned())?
        .starred = starred;
    text::sort_dictionary(&mut entries);
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(entries)
}

/// History “this should have been X” — add a vocab rule from a correction.
#[tauri::command]
pub(crate) fn add_correction(
    state: State<'_, Mutex<AppState>>,
    heard: String,
    written: String,
) -> Result<Vec<text::DictionaryEntry>, String> {
    let heard = heard.trim().to_owned();
    let written = written.trim().to_owned();
    if heard.is_empty() {
        return Err("heard text must not be empty".to_owned());
    }
    if written.is_empty() {
        return Err("correction must not be empty".to_owned());
    }
    if heard.eq_ignore_ascii_case(&written) {
        return Err("correction is the same as what was heard".to_owned());
    }
    add_dictionary_entry(state, heard, written, Some(true), Some("vocab".into()))
}

/// One-click symbol presets (Superwhisper-style): voice models mangle symbols,
/// so "at sign" said aloud becomes "@". Skips triggers the user already has.
#[tauri::command]
pub(crate) fn add_symbol_presets(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<text::DictionaryEntry>, String> {
    const PRESETS: &[(&str, &str)] = &[
        ("at sign", "@"),
        ("dot com", ".com"),
        ("dot net", ".net"),
        ("dot org", ".org"),
        ("dot io", ".io"),
        ("hashtag", "#"),
        ("slash", "/"),
        ("underscore", "_"),
        ("dash", "-"),
    ];
    let s = state.lock().unwrap();
    let mut entries = text::load_dictionary(&s.data_dir);
    for (trigger, replacement) in PRESETS {
        if entries
            .iter()
            .any(|e| !e.is_snippet() && e.trigger.eq_ignore_ascii_case(trigger))
        {
            continue;
        }
        entries.insert(
            0,
            text::DictionaryEntry::new(new_id("d"), *trigger, *replacement),
        );
    }
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(entries)
}

#[tauri::command]
pub(crate) fn export_dictionary(
    state: State<'_, Mutex<AppState>>,
    path: String,
) -> Result<String, String> {
    let s = state.lock().unwrap();
    let entries = text::load_dictionary(&s.data_dir);
    let bytes = serde_json::to_vec_pretty(&entries).map_err(|e| e.to_string())?;
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(format!("exported {} rules → {path}", entries.len()))
}

/// Largest dictionary JSON `import_dictionary` will read (SEC-08). A full
/// 1000-rule dictionary is far below this.
pub(crate) const MAX_DICTIONARY_IMPORT_BYTES: u64 = 1024 * 1024;
const MAX_DICTIONARY_FIELD_CHARS: usize = 4096;

#[tauri::command]
pub(crate) fn import_dictionary(
    state: State<'_, Mutex<AppState>>,
    path: String,
) -> Result<Vec<text::DictionaryEntry>, String> {
    let meta = std::fs::metadata(&path).map_err(|e| format!("read file: {e}"))?;
    if !meta.is_file() {
        return Err("not a DictFlow dictionary file".to_owned());
    }
    if meta.len() > MAX_DICTIONARY_IMPORT_BYTES {
        return Err(format!(
            "dictionary file is too large ({} MB max)",
            MAX_DICTIONARY_IMPORT_BYTES / (1024 * 1024)
        ));
    }
    // Read at most the cap even if the file grew after the metadata check.
    let bytes = {
        use std::io::Read;
        let file = std::fs::File::open(&path).map_err(|e| format!("read file: {e}"))?;
        let mut buf = Vec::with_capacity(meta.len() as usize);
        file.take(MAX_DICTIONARY_IMPORT_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("read file: {e}"))?;
        if buf.len() as u64 > MAX_DICTIONARY_IMPORT_BYTES {
            return Err(format!(
                "dictionary file is too large ({} MB max)",
                MAX_DICTIONARY_IMPORT_BYTES / (1024 * 1024)
            ));
        }
        buf
    };
    let mut entries: Vec<text::DictionaryEntry> =
        serde_json::from_slice(&bytes).map_err(|_| "not a DictFlow dictionary file".to_owned())?;
    if entries.len() > 1000 {
        return Err("dictionary file has more than 1000 rules".to_owned());
    }
    for e in &mut entries {
        e.trigger = e.trigger.trim().to_owned();
        if e.trigger.is_empty() {
            return Err("dictionary file contains an empty trigger".to_owned());
        }
        if e.trigger.chars().count() > MAX_DICTIONARY_FIELD_CHARS
            || e.replacement.chars().count() > MAX_DICTIONARY_FIELD_CHARS
        {
            return Err("dictionary rule is too long".to_owned());
        }
        e.id = new_id("d");
    }
    let s = state.lock().unwrap();
    text::save_dictionary(&s.data_dir, &entries).map_err(|e| e.to_string())?;
    Ok(entries)
}

/// Set to `"owner/repo"` once the project is pushed to GitHub to enable the
/// in-app update check (see docs/RELEASE.md).
const UPDATE_CHECK_REPO: Option<&str> = None;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct UpdateInfo {
    current: String,
    latest: Option<String>,
    url: Option<String>,
    available: bool,
    configured: bool,
}

#[tauri::command]
pub(crate) async fn check_for_updates() -> Result<UpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_owned();
    let Some(repo) = UPDATE_CHECK_REPO else {
        return Ok(UpdateInfo {
            current,
            latest: None,
            url: None,
            available: false,
            configured: false,
        });
    };
    #[derive(Deserialize)]
    struct GhRelease {
        tag_name: String,
        html_url: String,
    }
    let release: GhRelease = reqwest::Client::new()
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("User-Agent", "dictflow")
        .header("Accept", "application/vnd.github.v3+json")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let latest = release.tag_name.trim_start_matches('v').to_owned();
    Ok(UpdateInfo {
        available: latest != current,
        url: Some(release.html_url),
        latest: Some(release.tag_name),
        current,
        configured: true,
    })
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ProviderStatus {
    audio_key_masked: String,
    llm_key_masked: String,
    has_audio_key: bool,
    has_llm_key: bool,
    default_prompt: String,
    prompt_presets: HashMap<String, String>,
}

#[tauri::command]
pub(crate) fn get_provider_status(state: State<'_, Mutex<AppState>>) -> ProviderStatus {
    let dir = state.lock().unwrap().data_dir.clone();
    let s = polish::load_secrets(&dir);
    ProviderStatus {
        audio_key_masked: polish::mask_key(&s.audio_api_key),
        llm_key_masked: polish::mask_key(&s.llm_api_key),
        has_audio_key: !s.audio_api_key.trim().is_empty(),
        has_llm_key: !s.llm_api_key.trim().is_empty(),
        default_prompt: polish::default_prompt().to_owned(),
        prompt_presets: polish::prompt_catalog(),
    }
}

#[tauri::command]
pub(crate) fn set_provider_secrets(
    state: State<'_, Mutex<AppState>>,
    audio_api_key: Option<String>,
    llm_api_key: Option<String>,
) -> Result<ProviderStatus, String> {
    let dir = state.lock().unwrap().data_dir.clone();
    // A key containing `…` is the masked placeholder the UI shows for an
    // already-stored key: leave the stored value untouched. An empty string
    // clears the stored key (SEC-06: explicit clear/rotation path). `None`
    // means "unchanged".
    let mut clear_audio = false;
    let mut clear_llm = false;
    let mut s = polish::Secrets::default();
    if let Some(k) = audio_api_key {
        if k.trim().is_empty() {
            clear_audio = true;
        } else if !k.contains('…') {
            s.audio_api_key = polish::sanitize_api_key(&k)?;
        }
    }
    if let Some(k) = llm_api_key {
        if k.trim().is_empty() {
            clear_llm = true;
        } else if !k.contains('…') {
            s.llm_api_key = polish::sanitize_api_key(&k)?;
        }
    }
    if clear_audio || clear_llm {
        polish::clear_secrets(&dir, clear_audio, clear_llm).map_err(|e| e.to_string())?;
    }
    if !s.audio_api_key.is_empty() || !s.llm_api_key.is_empty() {
        polish::save_secrets(&dir, &s).map_err(|e| e.to_string())?;
    }
    Ok(get_provider_status(state))
}

#[tauri::command]
pub(crate) fn test_llm(state: State<'_, Mutex<AppState>>) -> Result<String, String> {
    let (settings, dir, runtime) = {
        let s = state.lock().unwrap();
        (s.settings.clone(), s.data_dir.clone(), s.s1_runtime.clone())
    };
    let cfg = polish_cfg(&settings, &dir);
    if cfg.llm_backend == "s1_mini" {
        let base = runtime
            .ensure(&dir, polish::safe_timeout_ms(cfg.llm_timeout_ms).max(15_000))
            .map_err(|e| format!("{e:#}"))?;
        return polish::polish_s1(
            &base,
            polish::safe_timeout_ms(cfg.llm_timeout_ms).max(15_000),
            &cfg.s1_styling,
            &cfg.s1_structure,
            &cfg.s1_context,
            "um hello world this is a test",
        )
        .map(|text| format!("S1-mini responded: {}", truncate(&text, 80)))
        .map_err(|e| format!("{e:#}"));
    }
    const SAMPLE: &str = "We need to create a multiple pointer. So first thing is when we click it will automatically fix the grammar. Second, if we are talking some pointer, it will automatically fix the pointer. Third, however wherever we need to make the changes.";
    match polish::polish(&polish::PolishArgs {
        backend: &cfg.llm_backend,
        base_url: &cfg.llm_api_base,
        api_key: &cfg.llm_api_key,
        model: &cfg.llm_api_model,
        preset: &cfg.llm_preset,
        custom_prompt: &cfg.llm_custom_prompt,
        temperature: cfg.llm_temperature,
        timeout_ms: polish::safe_timeout_ms(cfg.llm_timeout_ms).max(25_000),
        text: SAMPLE,
    }) {
        Ok(Some(text)) => Ok(format!("Cleanup responded: {}", truncate(&text, 500))),
        Ok(None) => Err("cleanup returned nothing".to_owned()),
        Err(e) => Err(format!("{e:#}")),
    }
}

#[tauri::command]
pub(crate) async fn test_audio_api(app: tauri::AppHandle) -> Result<String, String> {
    let (settings, dir) = {
        let st = app.state::<Mutex<AppState>>();
        let mut s = st.lock().unwrap();
        if s.recording {
            return Err("already recording — stop first".to_owned());
        }
        start_recording(&mut s).map_err(|e| e.to_string())?;
        (s.settings.clone(), s.data_dir.clone())
    };
    let _ = app.emit(crate::events::RECORDING, true);
    spawn_record_ticker(app.clone());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let wav = {
        let st = app.state::<Mutex<AppState>>();
        let mut s = st.lock().unwrap();
        if !s.recording {
            return Err("recording stopped early — try again".to_owned());
        }
        let (wav, _) = stop_and_save_wav(&mut s).map_err(|e| e.to_string())?;
        wav
    };
    let _ = app.emit(crate::events::RECORDING, false);
    let cfg = polish_cfg(&settings, &dir);
    let samples = match text::load_wav_mono_16k(&wav) {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&wav);
            return Err(e.to_string());
        }
    };
    if let Some(why) = devices::blank_audio(&samples, 16_000) {
        let _ = std::fs::remove_file(&wav);
        return Err(why.message().to_owned());
    }
    let bytes = std::fs::read(&wav).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&wav);
    let base = cfg.audio_api_base.clone();
    let key = cfg.audio_api_key.clone();
    let model = cfg.audio_api_model.clone();
    let timeout = polish::safe_timeout_ms(cfg.llm_timeout_ms).max(15_000);
    let result = tokio::task::spawn_blocking(move || {
        polish::transcribe_openai(&base, &key, &model, timeout, &bytes)
    })
    .await
    .map_err(|e| format!("audio test task failed: {e}"))?;
    match result {
        Ok(t) if t.trim().is_empty() => {
            Ok("Audio API accepted the clip (empty transcript — speak louder)".to_owned())
        }
        Ok(t) => Ok(format!("Audio API heard: {}", truncate(&t, 80))),
        Err(e) => {
            let msg = format!("{e:#}");
            if msg.contains("empty audio transcript") {
                Ok("Audio API accepted the clip (empty transcript — speak louder)".to_owned())
            } else {
                Err(msg)
            }
        }
    }
}

#[tauri::command]
pub(crate) fn get_settings(state: State<'_, Mutex<AppState>>) -> Settings {
    let mut s = state.lock().unwrap();
    if let Some((backend, base)) =
        polish::migrate_openrouter(&s.settings.llm_backend, &s.settings.llm_api_base)
    {
        s.settings.llm_backend = backend;
        s.settings.llm_api_base = base;
        s.save_settings();
    }
    s.settings.clone()
}

/// Bounds for the LLM request settings (REL-09). `set_settings` rejects values
/// outside these, and `polish_cfg`/the HTTP client clamp defensively as well.
pub(crate) const LLM_TIMEOUT_MIN_MS: u64 = polish::MIN_TIMEOUT_MS;
pub(crate) const LLM_TIMEOUT_MAX_MS: u64 = polish::MAX_TIMEOUT_MS;
pub(crate) const LLM_TEMPERATURE_MAX: f32 = 2.0;
pub(crate) const MAX_LANGUAGE_CHARS: usize = 16;

/// `auto` or a BCP-47-ish tag of 2–16 ASCII letters/hyphens (e.g. `en`, `en-US`).
pub(crate) fn valid_language(l: &str) -> bool {
    if l == "auto" {
        return true;
    }
    let len = l.len();
    (2..=MAX_LANGUAGE_CHARS).contains(&len)
        && l.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
        && l.starts_with(|c: char| c.is_ascii_alphabetic())
        && l.ends_with(|c: char| c.is_ascii_alphabetic())
        && !l.contains("--")
}

/// Validates the numeric LLM fields. Returns an error for invalid values
/// instead of silently rewriting them, so the UI can show what was rejected.
pub(crate) fn validate_llm_settings(timeout_ms: u64, temperature: f32) -> Result<(), String> {
    if !(LLM_TIMEOUT_MIN_MS..=LLM_TIMEOUT_MAX_MS).contains(&timeout_ms) {
        return Err(format!(
            "llm_timeout_ms must be between {LLM_TIMEOUT_MIN_MS} and {LLM_TIMEOUT_MAX_MS} ms"
        ));
    }
    if !temperature.is_finite() || !(0.0..=LLM_TEMPERATURE_MAX).contains(&temperature) {
        return Err(format!(
            "llm_temperature must be a number between 0 and {LLM_TEMPERATURE_MAX}"
        ));
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn set_settings(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
    settings: Settings,
) -> Result<Settings, String> {
    if models::find(&settings.model_id).is_none() {
        return Err(format!("unknown model: {}", settings.model_id));
    }
    let mut settings = settings;
    validate_llm_settings(settings.llm_timeout_ms, settings.llm_temperature)?;
    settings.language = settings.language.trim().to_owned();
    if !valid_language(&settings.language) {
        return Err(format!("invalid language: {}", settings.language));
    }
    settings.hotkey_key = normalize_talk_key(&settings.hotkey_key);
    if hotkey_vks(&settings.hotkey_key).is_none() && settings.hotkey_key != "CtrlAltSpace" {
        return Err(format!("unknown talk key: {}", settings.hotkey_key));
    }
    if !matches!(
        settings.recording_mode.as_str(),
        "hold" | "toggle" | "double_tap"
    ) {
        return Err(format!(
            "unknown recording mode: {}",
            settings.recording_mode
        ));
    }
    if settings.audio_backend != "local" && settings.audio_backend != "openai_compat" {
        return Err(format!("unknown audio backend: {}", settings.audio_backend));
    }
    if let Some((backend, base)) =
        polish::migrate_openrouter(&settings.llm_backend, &settings.llm_api_base)
    {
        settings.llm_backend = backend;
        settings.llm_api_base = base;
    }
    if !matches!(
        settings.llm_backend.as_str(),
        "off" | "s1_mini" | "local" | "openai_compat" | "openrouter" | "anthropic"
    ) {
        return Err(format!("unknown LLM backend: {}", settings.llm_backend));
    }
    if !matches!(
        settings.s1_styling.as_str(),
        "casual" | "semi-casual" | "semi-formal" | "formal"
    ) {
        return Err(format!("unknown S1-mini styling: {}", settings.s1_styling));
    }
    if !matches!(settings.s1_structure.as_str(), "prose" | "lists") {
        return Err(format!(
            "unknown S1-mini structure: {}",
            settings.s1_structure
        ));
    }
    if !matches!(settings.s1_context.as_str(), "general" | "email") {
        return Err(format!("unknown S1-mini context: {}", settings.s1_context));
    }
    if settings.llm_backend == "s1_mini"
        && settings.llm_enabled
        && !matches!(settings.language.as_str(), "en" | "en-US" | "en-GB")
    {
        return Err("S1-mini is English-only; select English as the dictation language".to_owned());
    }
    let edge = overlay::DockEdge::parse(&settings.overlay_edge)
        .ok_or_else(|| format!("unknown overlay edge: {}", settings.overlay_edge))?;
    let paste = validate_utility_key(&settings.paste_last_key, &settings.copy_last_key)?;
    let copy = validate_utility_key(&settings.copy_last_key, &settings.paste_last_key)?;
    if !polish::PRESETS.contains(&settings.llm_preset.as_str()) {
        settings.llm_preset = "clean".to_owned();
    }
    settings.overlay_edge = edge.as_str().to_owned();
    settings.paste_last_key = shortcuts::format_shortcut(&paste);
    settings.copy_last_key = shortcuts::format_shortcut(&copy);
    settings.refine_selection_key = validate_refine_key(
        &settings.refine_selection_key,
        &[&settings.paste_last_key, &settings.copy_last_key],
    )?;
    let mut s = state.lock().unwrap();
    if settings.llm_backend == "s1_mini"
        && settings.llm_enabled
        && (!text_models::valid_model_size(&s.data_dir) || !text_models::runtime_ready(&s.data_dir))
    {
        return Err("install S1-mini before enabling it".to_owned());
    }
    let stop_s1 = s.settings.llm_backend == "s1_mini"
        && (settings.llm_backend != "s1_mini" || !settings.llm_enabled);
    if stop_s1 && s.transcribing {
        return Err("wait for the current transcription before disabling S1-mini".to_owned());
    }
    let warm = settings.model_id != s.settings.model_id
        && models::find(&settings.model_id)
            .is_some_and(|m| m.engine == EngineKind::Parakeet && m.is_downloaded(&s.data_dir));
    let warm_id = settings.model_id.clone();
    s.settings = settings.clone();
    s.save_settings();
    if warm {
        s.transcriber.preload(&warm_id);
    }
    let runtime_to_stop = stop_s1.then(|| s.s1_runtime.clone());
    drop(s);
    if let Some(runtime) = runtime_to_stop {
        runtime.shutdown();
    }
    // Keep the Fn-key tap in the matching mode (Fn, Fn+Ctrl, or idle).
    set_fn_mode(&settings.hotkey_key);
    apply_hotkey_registration(&app);
    apply_utility_shortcuts(&app);
    apply_overlay_visibility(&app);
    Ok(settings)
}

/// Global-shortcut helper (Copy last). Called from `main.rs`, not the frontend.
pub(crate) fn copy_last(state: State<'_, Mutex<AppState>>) -> Result<String, String> {
    let text = last_text(&state.lock().unwrap())
        .ok_or_else(|| "nothing to copy — dictate first".to_owned())?;
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text.clone()).map_err(|e| e.to_string())?;
    Ok(format!("copied: {}", truncate(&text, 80)))
}

/// Global-shortcut helper (Paste last). Called from `main.rs`, not the frontend.
pub(crate) fn paste_last(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
    remember_paste_target(&app);
    let (text, saved) = {
        let s = state.lock().unwrap();
        (
            last_text(&s).ok_or_else(|| "nothing to paste — dictate first".to_owned())?,
            s.paste_target,
        )
    };
    paste_text(&app, &text, paste_target_for(&app, saved)).map_err(|e| format!("{e:#}"))?;
    Ok(format!("pasted: {}", truncate(&text, 80)))
}

/// The overlay webview reports the pill's morphed footprint (logical px,
/// window-relative) so the hover gate tracks the visible pill area.
#[tauri::command]
pub(crate) fn set_overlay_hit_rect(
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) {
    crate::hover::set_hit_rect(&app, x, y, w, h);
}

/// Wheel-of-press latch: while the overlay webview holds a pointer, keep the
/// window clickable regardless of cursor drift during a drag.
#[tauri::command]
pub(crate) fn set_overlay_drag(active: bool) {
    crate::hover::set_press(active);
}

/// Saves the dropped pill position. Called by `end_overlay_move`, not the frontend.
#[allow(clippy::too_many_arguments)] // placement needs the full saved pose
pub(crate) fn set_overlay_pose(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
    edge: String,
    offset: i32,
    free: bool,
    x: i32,
    y: i32,
    screen_w: i32,
    screen_h: i32,
) -> Result<Settings, String> {
    let parsed = if free {
        overlay::nearest_edge(x, y, screen_w, screen_h)
    } else {
        overlay::DockEdge::parse(&edge).ok_or_else(|| format!("unknown overlay edge: {edge}"))?
    };
    let mut s = state.lock().unwrap();
    s.settings.overlay_edge = parsed.as_str().to_owned();
    s.settings.overlay_offset = offset;
    s.settings.overlay_free = free;
    if free {
        s.settings.overlay_x = x;
        s.settings.overlay_y = y;
        s.settings.overlay_screen_w = screen_w;
        s.settings.overlay_screen_h = screen_h;
    }
    s.save_settings();
    let out = s.settings.clone();
    drop(s);
    apply_overlay_visibility(&app);
    Ok(out)
}

#[tauri::command]
pub(crate) fn begin_overlay_move() {
    begin_overlay_drag();
}

#[tauri::command]
pub(crate) fn move_overlay_by(app: tauri::AppHandle, dx: f64, dy: f64) {
    drag_overlay_by(&app, dx, dy);
}

/// Finish a drag. A drag that moved saves the drop as the new place, and that
/// place is used on every display.
#[tauri::command]
pub(crate) fn end_overlay_move(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
    moved: bool,
) -> Result<(), String> {
    let Some(pose) = end_overlay_drag(moved) else {
        return Ok(());
    };
    set_overlay_pose(
        app,
        state,
        "bottom".to_owned(),
        0,
        true,
        pose.center_x,
        pose.center_y,
        pose.screen_w,
        pose.screen_h,
    )
    .map(|_| ())
}

#[tauri::command]
pub(crate) fn onboard_step(current: String, backward: bool) -> Result<String, String> {
    let step = onboarding::OnboardStep::parse(&current)
        .ok_or_else(|| format!("unknown onboard step: {current}"))?;
    let next = if backward {
        onboarding::prev(step)
    } else {
        onboarding::next(step)
    };
    Ok(next.as_str().to_owned())
}

#[tauri::command]
pub(crate) fn delete_model(
    state: State<'_, Mutex<AppState>>,
    id: String,
) -> Result<String, String> {
    let entry = models::find(&id).ok_or_else(|| format!("unknown model: {id}"))?;
    let mut s = state.lock().unwrap();
    let dir = entry.dir(&s.data_dir);
    if dir.exists() {
        // Note: if the model is currently loaded in the transcriber thread the
        // OS may hold the files open — then this fails with a sharing
        // violation and a restart clears it. Same class of issue as any
        // on-device model manager.
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    if s.settings.model_id == id {
        s.settings.model_id = models::default_model_id();
        s.save_settings();
    }
    Ok(format!("deleted {}", entry.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn stream_verify_accepts_exact_size_and_hash_across_chunks() {
        let mut v = StreamVerify::new(Some(3));
        v.push(b"a").unwrap();
        v.push(b"bc").unwrap();
        assert_eq!(v.finish(Some(ABC_SHA256)), Ok(3));
    }

    #[test]
    fn stream_verify_hashes_nothing_beyond_expected_size() {
        // The catalog size is an exact count: one byte more must be rejected
        // on that chunk, with no slack.
        let mut v = StreamVerify::new(Some(3));
        v.push(b"ab").unwrap();
        assert_eq!(
            v.push(b"cd"),
            Err(VerifyError::Overflow { expected: 3, got: 4 })
        );
        // The rejected chunk was not counted or hashed.
        assert_eq!(v.received, 2);
        assert_eq!(
            v.finish(Some(ABC_SHA256)),
            Err(VerifyError::Incomplete { expected: 3, got: 2 })
        );
    }

    #[test]
    fn stream_verify_rejects_incomplete_stream() {
        let mut v = StreamVerify::new(Some(3));
        v.push(b"ab").unwrap();
        assert_eq!(
            v.finish(Some(ABC_SHA256)),
            Err(VerifyError::Incomplete { expected: 3, got: 2 })
        );
    }

    #[test]
    fn stream_verify_rejects_empty_stream_when_size_pinned() {
        let v = StreamVerify::new(Some(3));
        assert_eq!(
            v.finish(None),
            Err(VerifyError::Incomplete { expected: 3, got: 0 })
        );
    }

    #[test]
    fn stream_verify_rejects_wrong_sha256_at_right_size() {
        let mut v = StreamVerify::new(Some(3));
        v.push(b"abd").unwrap();
        assert_eq!(v.finish(Some(ABC_SHA256)), Err(VerifyError::ChecksumMismatch));
    }

    #[test]
    fn stream_verify_size_only_accepts_without_hash() {
        let mut v = StreamVerify::new(Some(3));
        v.push(b"xyz").unwrap();
        assert_eq!(v.finish(None), Ok(3));
    }

    #[test]
    fn stream_verify_unknown_size_still_checks_hash() {
        let mut v = StreamVerify::new(None);
        v.push(b"abc").unwrap();
        assert_eq!(v.finish(Some(ABC_SHA256)), Ok(3));

        let mut bad = StreamVerify::new(None);
        bad.push(b"abd").unwrap();
        assert_eq!(bad.finish(Some(ABC_SHA256)), Err(VerifyError::ChecksumMismatch));
    }

    #[test]
    fn stream_verify_unknown_size_and_no_hash_counts_bytes() {
        let mut v = StreamVerify::new(None);
        v.push(b"12345").unwrap();
        assert_eq!(v.finish(None), Ok(5));
    }

    #[test]
    fn redirect_policy_allows_only_upstream_cdn_over_https() {
        let url = |s: &str| reqwest::Url::parse(s).unwrap();

        // HuggingFace: same host, api cache, and the LFS CDN families.
        assert!(redirect_allowed(
            "huggingface.co",
            &url("https://huggingface.co/api/resolve-cache/models/a/b/rev/tokens.txt")
        ));
        assert!(redirect_allowed(
            "huggingface.co",
            &url("https://us.aws.cdn.hf.co/xet-bridge-us/abc/file")
        ));
        assert!(redirect_allowed(
            "huggingface.co",
            &url("https://cdn-lfs.huggingface.co/repos/abc/file")
        ));

        // GitHub release assets move to the *githubusercontent.com CDN.
        assert!(redirect_allowed(
            "github.com",
            &url("https://release-assets.githubusercontent.com/github-production-release-asset/1/2")
        ));

        // Never HTTPS → HTTP, never another host, never a look-alike suffix.
        assert!(!redirect_allowed(
            "huggingface.co",
            &url("http://us.aws.cdn.hf.co/file")
        ));
        assert!(!redirect_allowed(
            "huggingface.co",
            &url("https://evil.example/file")
        ));
        assert!(!redirect_allowed(
            "huggingface.co",
            &url("https://hf.co.evil.example/file")
        ));
        assert!(!redirect_allowed(
            "huggingface.co",
            &url("https://not-hf.co/file")
        ));
        assert!(!redirect_allowed(
            "github.com",
            &url("https://github.com.evil.example/file")
        ));
        assert!(!redirect_allowed(
            "github.com",
            &url("https://evil.example/file")
        ));
        // GitHub's asset host family is allowed; a look-alike is not.
        assert!(redirect_allowed(
            "github.com",
            &url("https://objects.githubusercontent.com/file")
        ));
        assert!(!redirect_allowed(
            "github.com",
            &url("https://githubusercontent.com.evil.example/file")
        ));
        // A host outside the allow-list gets no cross-host redirect at all.
        assert!(!redirect_allowed(
            "example.com",
            &url("https://cdn.example.com/file")
        ));
    }

    fn temp_test_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dictflow-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn audio_file_names_are_strictly_validated() {
        assert!(valid_audio_file_name("rec-1700000000000.wav"));
        assert!(valid_audio_file_name("file-123-456-789.wav"));
        assert!(valid_audio_file_name("A_b-c.wav"));
        assert!(!valid_audio_file_name("A_b-c.0.wav")); // only the .wav dot is allowed
        assert!(!valid_audio_file_name(""));
        assert!(!valid_audio_file_name(".wav"));
        assert!(!valid_audio_file_name("..wav"));
        assert!(!valid_audio_file_name("../rec.wav"));
        assert!(!valid_audio_file_name("..\\rec.wav"));
        assert!(!valid_audio_file_name("C:\\x.wav"));
        assert!(!valid_audio_file_name("sub/rec.wav"));
        assert!(!valid_audio_file_name("rec.WAV")); // extension must be lowercase `.wav`
        assert!(!valid_audio_file_name("rec.mp3"));
        assert!(!valid_audio_file_name("rec.wav\0"));
        assert!(!valid_audio_file_name("rec 1.wav"));
        assert!(!valid_audio_file_name("rec.1.wav"));
        assert!(!valid_audio_file_name(&format!("{}.wav", "a".repeat(125))));
        assert!(valid_audio_file_name(&format!("{}.wav", "a".repeat(124))));
    }

    #[test]
    fn history_audio_name_strips_directories() {
        assert_eq!(
            history_audio_name("/home/u/.local/share/dictflow/recordings/rec-1.wav").as_deref(),
            Some("rec-1.wav")
        );
        assert_eq!(
            history_audio_name("C:/Users/u/AppData/recordings/file-9.wav").as_deref(),
            Some("file-9.wav")
        );
        #[cfg(target_os = "windows")]
        assert_eq!(
            history_audio_name("C:\\Users\\u\\AppData\\recordings\\file-9.wav").as_deref(),
            Some("file-9.wav")
        );
        assert_eq!(history_audio_name("/tmp/other.wav/missing"), None);
        assert_eq!(history_audio_name(""), None);
        assert_eq!(history_audio_name("no-extension"), None);
    }

    #[test]
    fn language_validation() {
        assert!(valid_language("auto"));
        assert!(valid_language("en"));
        assert!(valid_language("en-US"));
        assert!(valid_language("zh-Hant-TW"));
        assert!(valid_language("pt-BR"));
        assert!(!valid_language(""));
        assert!(!valid_language("e"));
        assert!(!valid_language("en_US"));
        assert!(!valid_language("en us"));
        assert!(!valid_language("-en"));
        assert!(!valid_language("en-"));
        assert!(!valid_language("en--US"));
        assert!(!valid_language("en1"));
        assert!(!valid_language("englishlanguagexy")); // 17 chars
        assert!(!valid_language("日本語"));
        assert!(!valid_language("en\n"));
    }

    #[test]
    fn llm_settings_are_validated_not_silently_rewritten() {
        assert!(validate_llm_settings(1_000, 0.0).is_ok());
        assert!(validate_llm_settings(120_000, 2.0).is_ok());
        assert!(validate_llm_settings(8_000, 0.2).is_ok());
        assert!(validate_llm_settings(999, 0.2).is_err());
        assert!(validate_llm_settings(0, 0.2).is_err());
        assert!(validate_llm_settings(120_001, 0.2).is_err());
        assert!(validate_llm_settings(u64::MAX, 0.2).is_err());
        assert!(validate_llm_settings(8_000, -0.1).is_err());
        assert!(validate_llm_settings(8_000, 2.01).is_err());
        assert!(validate_llm_settings(8_000, f32::NAN).is_err());
        assert!(validate_llm_settings(8_000, f32::INFINITY).is_err());
        assert!(validate_llm_settings(8_000, f32::NEG_INFINITY).is_err());
        // Defensive clamps used by the client layer (polish.rs).
        assert_eq!(polish::safe_timeout_ms(0), LLM_TIMEOUT_MIN_MS);
        assert_eq!(polish::safe_timeout_ms(u64::MAX), LLM_TIMEOUT_MAX_MS);
        assert_eq!(polish::safe_timeout_ms(8_000), 8_000);
        assert_eq!(polish::safe_temperature(-1.0), 0.0);
        assert_eq!(polish::safe_temperature(9.0), 2.0);
        assert_eq!(polish::safe_temperature(f32::NAN), 0.2);
        assert_eq!(polish::safe_temperature(f32::INFINITY), 0.2);
    }

            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn integrity_marker_matches_only_the_pinned_size_and_hash() {
        let dir = temp_test_dir("marker");
        let dest = dir.join("encoder.int8.onnx");
        let marker = integrity_marker_path(&dest);
        assert_eq!(marker, dir.join("encoder.int8.verified"));
        assert_ne!(marker, dest.with_extension("part"));

        // No marker (e.g. an older or foreign download) is never trusted.
        std::fs::write(&dest, b"abc").unwrap();
        assert!(!has_integrity_marker(&dest, 3, Some(ABC_SHA256)));

        write_integrity_marker(&dest, 3, Some(ABC_SHA256)).unwrap();
        assert!(has_integrity_marker(&dest, 3, Some(ABC_SHA256)));
        // A stale marker from an older byte pin or hash does not match.
        assert!(!has_integrity_marker(&dest, 4, Some(ABC_SHA256)));
        assert!(!has_integrity_marker(&dest, 3, Some("bad")));

        // Size-only (hash-less) entries use their own marker tag.
        write_integrity_marker(&dest, 3, None).unwrap();
        assert!(has_integrity_marker(&dest, 3, None));
        assert!(!has_integrity_marker(&dest, 3, Some(ABC_SHA256)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keep_existing_file_uses_marker_before_hashing() {
        let dir = temp_test_dir("keep-marker");
        let dest = dir.join("encoder.onnx");
        std::fs::write(&dest, b"abc").unwrap();
        write_integrity_marker(&dest, 3, Some(ABC_SHA256)).unwrap();
        let mut hashed = false;
        assert!(keep_existing_file(&dest, 3, Some(ABC_SHA256), || {
            hashed = true;
            false
        }));
        assert!(!hashed, "a matching verified marker must short-circuit hashing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keep_existing_file_hashes_without_marker() {
        let dir = temp_test_dir("keep-hash");
        let dest = dir.join("encoder.onnx");
        std::fs::write(&dest, b"abc").unwrap();

        // Exact size, no marker, pinned hash: ask the hash check and trust it.
        assert!(keep_existing_file(&dest, 3, Some(ABC_SHA256), || true));
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), || false));
        // Hash mismatch is not rescued by a stale marker either.
        write_integrity_marker(&dest, 3, Some("bad")).unwrap();
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), || false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keep_existing_file_rejects_bad_sizes_and_hashless_foreign_files() {
        let dir = temp_test_dir("keep-size");
        let dest = dir.join("encoder.onnx");
        let never = || panic!("verify must not run for a wrong-size or hash-less file");

        // Missing.
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), never));
        // Zero-byte and truncated.
        std::fs::write(&dest, b"").unwrap();
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), never));
        std::fs::write(&dest, b"ab").unwrap();
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), never));
        // Oversized.
        std::fs::write(&dest, b"abcd").unwrap();
        assert!(!keep_existing_file(&dest, 3, Some(ABC_SHA256), never));
        // Exact size but size-only pin with no verified marker: refetch.
        std::fs::write(&dest, b"abc").unwrap();
        assert!(!keep_existing_file(&dest, 3, None, never));
        // With our verified marker a size-only file is kept.
        write_integrity_marker(&dest, 3, None).unwrap();
        assert!(keep_existing_file(&dest, 3, None, never));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn total_timeout_scales_with_file_size() {
        // Unknown size: rely on connect + read-idle timeouts alone.
        assert_eq!(download_total_timeout(None), None);
        // Small files get the 15-minute floor.
        assert_eq!(
            download_total_timeout(Some(0)),
            Some(Duration::from_secs(15 * 60))
        );
        assert_eq!(
            download_total_timeout(Some(10 * 1024 * 1024)),
            Some(Duration::from_secs(15 * 60))
        );
        // Default parakeet-v3 encoder (653,312,901 bytes) on a 128 KiB/s floor:
        // 5 min grace + ceil(653312901 / 131072) = 5 min + 4985 s = 88 min 5 s.
        // (A fixed 15-minute cap would need ~5.8 Mbps; this allows ~1 Mbps.)
        let encoder = download_total_timeout(Some(653_312_901)).unwrap();
        assert_eq!(encoder, Duration::from_secs(5 * 60 + 4985));
        assert!(encoder > Duration::from_secs(60 * 60));
        // Exactly at the 128 KiB/s floor a full encoder fits inside the budget.
        assert!(encoder.as_secs() >= 653_312_901 / DOWNLOAD_SLOW_FLOOR_BYTES_PER_SEC);
        // Whisper Small and S1-mini also get more than the old fixed 15 min.
        assert!(download_total_timeout(Some(487_614_201)).unwrap() > Duration::from_secs(60 * 60));
        assert!(download_total_timeout(Some(text_models::S1_BYTES)).unwrap() > Duration::from_secs(60 * 60));
        // Monotonic in size up to the hard ceiling.
        assert!(
            download_total_timeout(Some(100_000_000))
                <= download_total_timeout(Some(200_000_000))
        );
        assert_eq!(
            download_total_timeout(Some(500_000_000_000)),
            Some(DOWNLOAD_MAX_TOTAL_TIMEOUT)
        );
        assert_eq!(DOWNLOAD_MAX_TOTAL_TIMEOUT, Duration::from_secs(4 * 60 * 60));
    }

    #[test]
    fn timeout_messages_are_readable() {
        assert_eq!(describe_timeout(Duration::from_secs(45)), "45 s");
        assert_eq!(describe_timeout(Duration::from_secs(15 * 60)), "15 min");
        // 5 min grace + 4985 s transfer = 88 min 5 s -> shown as hours+minutes.
        assert_eq!(describe_timeout(Duration::from_secs(5 * 60 + 4985)), "1 h 28 min");
        assert_eq!(describe_timeout(Duration::from_secs(2 * 3600)), "2 h");
        assert_eq!(describe_timeout(Duration::from_secs(4 * 3600 + 90)), "4 h 1 min");
        assert_eq!(describe_timeout(Duration::from_millis(20)), "20 ms");
    }

    #[tokio::test]
    async fn stage_download_commits_verified_file_and_removes_part() {
        let dir = temp_test_dir("stage-ok");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(false);
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            Some(Duration::from_secs(30)),
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"a").await?;
                destination.write_chunk(b"bc").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert_eq!(got, Ok(3));
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert!(!dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_removes_part_on_cancel() {
        let dir = temp_test_dir("stage-cancel");
        let dest = dir.join("weights.bin");
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_for_source = cancel.clone();
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            Some(Duration::from_secs(30)),
            &cancel,
            move |mut destination, _cancel| {
                let cancel = cancel_for_source.clone();
                async move {
                    destination.write_chunk(b"ab").await?;
                    cancel.store(true, Ordering::Relaxed);
                    Ok((destination, SourceOutcome::Cancelled))
                }
            },
        )
        .await;
        assert_eq!(got, Err("download cancelled".to_owned()));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_removes_part_when_already_cancelled() {
        // Cancel before the first chunk: no `.part` is left behind either.
        let dir = temp_test_dir("stage-precancel");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(true);
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            Some(Duration::from_secs(30)),
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"abc").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert_eq!(got, Err("download cancelled".to_owned()));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_removes_part_on_error() {
        let dir = temp_test_dir("stage-error");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(false);
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            Some(Duration::from_secs(30)),
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"ab").await?;
                Err("download weights.bin: connection reset".to_owned())
            },
        )
        .await;
        assert_eq!(got, Err("download weights.bin: connection reset".to_owned()));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_removes_part_on_timeout() {
        let dir = temp_test_dir("stage-timeout");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(false);
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            Some(Duration::from_millis(20)),
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"ab").await?;
                // Simulate a stalled connection that never delivers the rest.
                std::future::pending::<()>().await;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        let err = got.expect_err("timeout must fail the download");
        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(err.contains("20 ms"), "unexpected error: {err}");
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_removes_part_on_checksum_and_size_errors() {
        let dir = temp_test_dir("stage-verify");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(false);

        // Wrong SHA-256 at the right size.
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            None,
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"abd").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert_eq!(
            got,
            Err("weights.bin failed checksum verification".to_owned())
        );
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());

        // Overflow: one byte past the pinned size.
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            None,
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"abcd").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert!(got.unwrap_err().contains("exceeded its pinned size"));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());

        // Under-size: stream ends early.
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            None,
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"ab").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert!(got.unwrap_err().contains("incomplete"));
        assert!(!dest.exists());
        assert!(!dest.with_extension("part").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stage_download_without_total_timeout_relies_on_idle_timeout() {
        // `download_total_timeout(None) == None`: the stage must still complete
        // and verify normally when no overall cap is set.
        let dir = temp_test_dir("stage-no-cap");
        let dest = dir.join("weights.bin");
        let cancel = AtomicBool::new(false);
        assert_eq!(download_total_timeout(None), None);
        let got = stage_download(
            "weights.bin",
            &dest,
            Some(3),
            Some(ABC_SHA256),
            None,
            &cancel,
            |mut destination, _cancel| async move {
                destination.write_chunk(b"abc").await?;
                Ok((destination, SourceOutcome::Done))
            },
        )
        .await;
        assert_eq!(got, Ok(3));
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_client_rejects_plain_http_urls() {
        assert!(download_client("http://huggingface.co/a/b").is_err());
        assert!(download_client("not a url").is_err());
        assert!(download_client("https://huggingface.co/a/b").is_ok());
    }
}
