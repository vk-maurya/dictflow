//! IPC event names shared between Rust emitters and the frontend listeners.
//! Keep in sync with `src/main.ts` and `src/overlay.ts`.

pub(crate) const RECORDING: &str = "dictflow://recording";
pub(crate) const TRANSCRIBING: &str = "dictflow://transcribing";
pub(crate) const REFINING: &str = "dictflow://refining";
pub(crate) const REFINE_NOTICE: &str = "dictflow://refine-notice";
pub(crate) const DOWNLOAD: &str = "dictflow://download";
pub(crate) const DOWNLOAD_PROGRESS: &str = "dictflow://download-progress";
pub(crate) const HISTORY_UPDATED: &str = "dictflow://history-updated";
pub(crate) const LEVEL: &str = "dictflow://level";
pub(crate) const COMMITTED: &str = "dictflow://committed";
pub(crate) const CLEANUP_FALLBACK: &str = "dictflow://cleanup-fallback";
pub(crate) const SESSION_WARN: &str = "dictflow://session-warn";
pub(crate) const DEVICE_FALLBACK: &str = "dictflow://device-fallback";
#[cfg(target_os = "macos")]
pub(crate) const PERMISSIONS: &str = "dictflow://permissions";
pub(crate) const OVERLAY_EDGE: &str = "dictflow://overlay-edge";
pub(crate) const OVERLAY_HOVER: &str = "dictflow://overlay-hover";
