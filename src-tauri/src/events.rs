//! IPC event names shared between Rust emitters and the frontend listeners.
//! Keep in sync with `src/main.ts` and `src/overlay.ts`.

pub(crate) const RECORDING: &str = "dictflow://recording";
pub(crate) const TRANSCRIBING: &str = "dictflow://transcribing";
pub(crate) const REFINING: &str = "dictflow://refining";
pub(crate) const REFINE_NOTICE: &str = "dictflow://refine-notice";
pub(crate) const DICTATION_NOTICE: &str = "dictflow://dictation-notice";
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    #[test]
    fn frontend_listeners_match_event_names() {
        #[allow(unused_mut)]
        let mut expected: BTreeSet<&str> = [
            super::RECORDING,
            super::TRANSCRIBING,
            super::REFINING,
            super::REFINE_NOTICE,
            super::DICTATION_NOTICE,
            super::DOWNLOAD,
            super::DOWNLOAD_PROGRESS,
            super::HISTORY_UPDATED,
            super::LEVEL,
            super::COMMITTED,
            super::CLEANUP_FALLBACK,
            super::SESSION_WARN,
            super::DEVICE_FALLBACK,
            super::OVERLAY_EDGE,
            super::OVERLAY_HOVER,
        ]
        .into_iter()
        .collect();
        #[cfg(target_os = "macos")]
        expected.insert(super::PERMISSIONS);

        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
        let mut actual: BTreeSet<String> = BTreeSet::new();
        for file in ["main.ts", "overlay.ts"] {
            let text = std::fs::read_to_string(src.join(file)).expect("read frontend source");
            let mut rest = text.as_str();
            while let Some(at) = rest.find("\"dictflow://") {
                let after = &rest[at + 1..];
                let Some(end) = after.find('"') else { break };
                actual.insert(after[..end].to_string());
                rest = &after[end + 1..];
            }
        }
        let frontend: BTreeSet<String> = actual;

        let mut rust: BTreeSet<String> = expected.iter().map(|s| s.to_string()).collect();
        // PERMISSIONS is registered in main.ts on every platform but only
        // emitted from Rust (and declared in events.rs) on macOS.
        if !cfg!(target_os = "macos") {
            rust.insert("dictflow://permissions".to_string());
        }
        assert_eq!(
            frontend, rust,
            "dictflow:// event names in events.rs drifted from src/main.ts + src/overlay.ts"
        );
    }
}
