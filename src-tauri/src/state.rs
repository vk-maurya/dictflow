//! Process-wide app state: settings, history, live capture handles.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc, Mutex};

use tauri_plugin_global_shortcut::Shortcut;

use crate::engine::Transcriber;
use crate::focus;
use crate::models;
use crate::persist;
use crate::s1_runtime::S1Runtime;
use crate::segment_jobs::SegmentSession;
use crate::settings::{
    default_overlay_edge, default_overlay_offset, normalize_talk_key, HistoryItem, NewHistory,
    Settings, HISTORY_LIMIT,
};
use crate::stats::UsageStats;
use crate::text;

/// Handles for the live capture thread (owns the `!Send` cpal stream).
pub(crate) struct ActiveRecording {
    pub samples: Arc<Mutex<Vec<f32>>>,
    pub sample_rate: u32,
    pub stop: Arc<AtomicBool>,
    pub done: Arc<AtomicBool>,
    pub started_at: std::time::Instant,
    pub stream_error: Arc<AtomicBool>,
    /// Pause segmentation + background transcription for this take. Installed
    /// by the segmenter task shortly after recording starts, so short takes
    /// (and mic tests) never pay for it. `None` means the whole-WAV path.
    pub segments: Option<SegmentSession>,
}

pub(crate) struct AppState {
    pub recording: bool,
    pub transcribing: bool,
    /// True while the current recording was started by the talk key (a key
    /// release must not stop a UI/mic-button-started recording in hold mode).
    pub hotkey_owned: bool,
    pub active: Option<ActiveRecording>,
    pub settings: Settings,
    pub history: Vec<HistoryItem>,
    /// Lifetime usage; never cleared with history.
    pub stats: UsageStats,
    pub downloading: HashMap<String, Arc<AtomicBool>>,
    /// Currently registered paste-last / copy-last / refine shortcuts (so we can swap).
    pub utility_shortcuts: Vec<Shortcut>,
    /// True from the moment a refine shortcut is accepted until paste finishes.
    pub refine_busy: AtomicBool,
    /// True while the overlay should say Refining. Copy itself stays quiet.
    pub refining: bool,
    pub data_dir: PathBuf,
    pub transcriber: Transcriber,
    pub s1_runtime: S1Runtime,
    /// Last non-DictFlow foreground focus handle (HWND on Windows, PID on macOS).
    /// Overlay clicks must not steal the caret; we restore this before paste.
    pub paste_target: Option<focus::FocusHandle>,
    /// User-facing notices raised outside a Tauri command's return value
    /// (startup recovery, hotkey-path failures). The main webview drains them
    /// with `take_notices` and toasts each one.
    pub pending_notices: Vec<String>,
}

/// Delete a history item's audio file, but only when it really lives directly
/// inside the recordings directory. Guards the history-cap cleanup against a
/// crafted or stale `audio_path` pointing anywhere else on disk.
pub(crate) fn remove_recording_file(audio_path: &Option<String>, recordings_dir: &Path) {
    let Some(p) = audio_path else {
        return;
    };
    let (Ok(file), Ok(dir)) = (
        std::fs::canonicalize(Path::new(p)),
        std::fs::canonicalize(recordings_dir),
    ) else {
        return;
    };
    if file.parent() != Some(dir.as_path()) || !file.is_file() {
        return;
    }
    if let Err(e) = std::fs::remove_file(&file) {
        log::warn!("could not remove recording {}: {e}", file.display());
    }
}

impl AppState {
    pub(crate) fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }
    fn history_path(&self) -> PathBuf {
        self.data_dir.join("history.json")
    }

    fn note(&mut self, message: String) {
        log::warn!("{message}");
        self.pending_notices.push(message);
    }

    pub(crate) fn load_settings(&mut self) {
        let path = self.settings_path();
        let (parsed, notice) = persist::load_with_backup(&path, |bytes| {
            serde_json::from_slice::<Settings>(bytes).ok()
        });
        if let Some(notice) = notice {
            self.note(notice);
        }
        let Some(s) = parsed else {
            self.settings = Settings::default();
            return;
        };
        if models::find(&s.model_id).is_none() {
            self.settings = Settings::default();
            return;
        }
        self.settings = s;
        let mut migrated = false;
        let native = normalize_talk_key(&self.settings.hotkey_key);
        if native != self.settings.hotkey_key {
            self.settings.hotkey_key = native;
            migrated = true;
        }
        if self.settings.llm_backend == "s1_mini"
            && self.settings.llm_enabled
            && self.settings.language != "en"
        {
            self.settings.language = "en".to_owned();
            migrated = true;
        }
        // P1 first cut defaulted to top-left. Move that unset pose
        // to center-bottom so existing installs match the new default.
        if self.settings.overlay_edge == "top" && self.settings.overlay_offset == 0 {
            self.settings.overlay_edge = default_overlay_edge();
            self.settings.overlay_offset = default_overlay_offset();
            migrated = true;
        }
        if migrated {
            if let Err(e) = self.save_settings() {
                self.note(e);
            }
        }
    }

    pub(crate) fn save_settings(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(&self.settings)
            .map_err(|e| format!("Could not save settings: {e}"))?;
        persist::write_atomic(&self.settings_path(), &bytes)
            .map_err(|e| format!("Could not save settings: {e}"))
    }

    pub(crate) fn load_history(&mut self) {
        let path = self.history_path();
        // Current format, or migrate the v0.1 plain-text format.
        let (parsed, notice) = persist::load_with_backup(&path, |bytes| {
            if let Ok(items) = serde_json::from_slice::<Vec<HistoryItem>>(bytes) {
                return Some((items, false));
            }
            let texts = serde_json::from_slice::<Vec<String>>(bytes).ok()?;
            let items = texts
                .into_iter()
                .map(|text| HistoryItem {
                    text,
                    date_unix: 0,
                    duration_secs: 0.0,
                    model: String::new(),
                    audio_path: None,
                    raw_text: String::new(),
                    words_out: 0,
                    dict_hits: 0,
                    cleanup: String::new(),
                })
                .collect();
            Some((items, true))
        });
        if let Some(notice) = notice {
            self.note(notice);
        }
        if let Some((items, migrated)) = parsed {
            self.history = items;
            if migrated {
                if let Err(e) = self.save_history() {
                    self.note(e);
                }
            }
        }
    }

    pub(crate) fn save_history(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(&self.history)
            .map_err(|e| format!("Could not save history: {e}"))?;
        persist::write_atomic(&self.history_path(), &bytes)
            .map_err(|e| format!("Could not save history: {e}"))
    }

    /// File a new transcript, trim the history to [`HISTORY_LIMIT`], and delete
    /// the recordings of entries that fell off the end. Returns an error when
    /// the history or stats could not be written to disk.
    pub(crate) fn push_history(&mut self, item: NewHistory) -> Result<(), String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let words_out = text::word_count(&item.text);
        let raw_words = if item.raw_text.is_empty() {
            words_out
        } else {
            text::word_count(&item.raw_text)
        };
        self.stats.record(
            now,
            words_out as u64,
            item.duration_secs,
            raw_words as u64,
            item.dict_hits as u64,
        );
        let stats_res = self.stats.save(&self.data_dir);
        self.history.insert(
            0,
            HistoryItem {
                text: item.text,
                date_unix: now,
                duration_secs: item.duration_secs,
                model: item.model,
                audio_path: item.audio_path,
                raw_text: item.raw_text,
                words_out,
                dict_hits: item.dict_hits,
                cleanup: item.cleanup,
            },
        );
        let dropped = if self.history.len() > HISTORY_LIMIT {
            self.history.split_off(HISTORY_LIMIT)
        } else {
            Vec::new()
        };
        let history_res = self.save_history();
        // Only remove recordings once the trimmed list is safely on disk; if
        // the save failed the old history.json still references these files.
        if history_res.is_ok() && !dropped.is_empty() {
            let recordings = self.data_dir.join("recordings");
            for item in &dropped {
                remove_recording_file(&item.audio_path, &recordings);
            }
        }
        let mut errors = Vec::new();
        if let Err(e) = stats_res {
            errors.push(format!("Could not save usage stats: {e}"));
        }
        if let Err(e) = history_res {
            errors.push(e);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(" "))
        }
    }

    /// First launch after upgrade: fill the ledger from whatever history is
    /// still on disk. Later clear-all leaves stats.json alone.
    pub(crate) fn seed_stats_from_history(&mut self) {
        if !self.stats.is_empty() || self.history.is_empty() {
            return;
        }
        for h in &self.history {
            let words = if h.words_out > 0 {
                h.words_out as u64
            } else {
                text::word_count(&h.text) as u64
            };
            let raw = if h.raw_text.is_empty() {
                words
            } else {
                text::word_count(&h.raw_text) as u64
            };
            self.stats
                .record(h.date_unix, words, h.duration_secs, raw, h.dict_hits as u64);
        }
        let res = self.stats.save(&self.data_dir);
        if let Err(e) = res {
            self.note(format!("Could not save usage stats: {e}"));
        }
    }
}

/// Test-only: a fresh `AppState` backed by a unique temp data dir.
#[cfg(test)]
pub(crate) fn test_state() -> AppState {
    AppState {
        recording: false,
        transcribing: false,
        hotkey_owned: false,
        active: None,
        settings: Settings::default(),
        history: Vec::new(),
        stats: UsageStats::default(),
        downloading: HashMap::new(),
        utility_shortcuts: Vec::new(),
        refine_busy: AtomicBool::new(false),
        refining: false,
        data_dir: test_data_dir("dictflow-test"),
        transcriber: Transcriber::spawn(std::env::temp_dir()),
        s1_runtime: S1Runtime::new(),
        paste_target: None,
        pending_notices: Vec::new(),
    }
}

/// Test-only: unique temp directory name for one test's isolated data.
#[cfg(test)]
pub(crate) fn test_data_dir(prefix: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{HistoryItem, NewHistory, HISTORY_LIMIT};

    #[test]
    fn history_is_capped_at_limit() {
        let mut s = test_state();
        for i in 0..(HISTORY_LIMIT + 10) {
            s.push_history(NewHistory {
                text: format!("item {i}"),
                raw_text: format!("raw {i}"),
                duration_secs: 1.0,
                model: "test".to_owned(),
                audio_path: None,
                dict_hits: 0,
                cleanup: "full".to_owned(),
            })
            .expect("history saves to the temp dir");
        }
        assert_eq!(s.history.len(), HISTORY_LIMIT);
        assert_eq!(
            s.history.first().unwrap().text,
            format!("item {}", HISTORY_LIMIT + 9)
        );
        assert_eq!(s.stats.lifetime_dictations, (HISTORY_LIMIT + 10) as u64);
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn history_cap_deletes_dropped_recordings_only() {
        let mut s = test_state();
        let rec_dir = s.data_dir.join("recordings");
        std::fs::create_dir_all(&rec_dir).unwrap();
        let outside = s.data_dir.join("outside.wav");
        std::fs::write(&outside, b"keep").unwrap();
        // The newest entry points outside the recordings dir: trimming must
        // never touch it because it is not a recording we own.
        s.push_history(NewHistory {
            text: "outside".into(),
            raw_text: "outside".into(),
            duration_secs: 1.0,
            model: "test".into(),
            audio_path: Some(outside.display().to_string()),
            dict_hits: 0,
            cleanup: "full".into(),
        })
        .unwrap();
        let mut paths = Vec::new();
        for i in 0..(HISTORY_LIMIT - 1) {
            let p = rec_dir.join(format!("rec-{i}.wav"));
            std::fs::write(&p, b"wav").unwrap();
            paths.push(p.clone());
            s.push_history(NewHistory {
                text: format!("item {i}"),
                raw_text: format!("raw {i}"),
                duration_secs: 1.0,
                model: "test".into(),
                audio_path: Some(p.display().to_string()),
                dict_hits: 0,
                cleanup: "full".into(),
            })
            .unwrap();
        }
        // History is full (outside + 99 recordings).
        assert_eq!(s.history.len(), HISTORY_LIMIT);
        // Pushing one more drops the outside entry: its file is never deleted.
        let filler = rec_dir.join("rec-99.wav");
        std::fs::write(&filler, b"wav").unwrap();
        s.push_history(NewHistory {
            text: "filler".into(),
            raw_text: "filler".into(),
            duration_secs: 1.0,
            model: "test".into(),
            audio_path: Some(filler.display().to_string()),
            dict_hits: 0,
            cleanup: "full".into(),
        })
        .unwrap();
        assert!(outside.exists(), "files outside recordings/ are never deleted");
        assert!(paths.iter().all(|p| p.exists()), "no recording dropped yet");
        // Pushing the newest now drops rec-0, whose recording is deleted.
        let newest = rec_dir.join("rec-newest.wav");
        std::fs::write(&newest, b"wav").unwrap();
        s.push_history(NewHistory {
            text: "newest".into(),
            raw_text: "newest".into(),
            duration_secs: 1.0,
            model: "test".into(),
            audio_path: Some(newest.display().to_string()),
            dict_hits: 0,
            cleanup: "full".into(),
        })
        .unwrap();
        assert_eq!(s.history.len(), HISTORY_LIMIT);
        assert!(!paths[0].exists(), "dropped recording is deleted");
        for p in &paths[1..] {
            assert!(p.exists(), "kept recordings stay: {}", p.display());
        }
        assert!(filler.exists());
        assert!(newest.exists());
        // Recordings still referenced by history are all present.
        for item in &s.history {
            let p = item.audio_path.as_ref().unwrap();
            assert!(Path::new(p).exists(), "referenced recording missing: {p}");
        }
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn clear_history_keeps_stats() {
        let mut s = test_state();
        s.push_history(NewHistory {
            text: "hello world".into(),
            raw_text: "hello um world".into(),
            duration_secs: 2.0,
            model: "test".into(),
            audio_path: None,
            dict_hits: 1,
            cleanup: "full".into(),
        })
        .unwrap();
        assert_eq!(s.stats.lifetime_dictations, 1);
        assert_eq!(s.stats.lifetime_words, 2);
        s.history.clear();
        s.save_history().unwrap();
        assert!(s.history.is_empty());
        assert_eq!(s.stats.lifetime_dictations, 1);
        assert_eq!(s.stats.lifetime_words, 2);
        let reloaded = UsageStats::load(&s.data_dir);
        assert_eq!(reloaded.lifetime_dictations, 1);
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn load_history_recovers_backup_and_reports_corruption() {
        let mut s = test_state();
        for text in ["first", "second"] {
            s.push_history(NewHistory {
                text: text.into(),
                raw_text: text.into(),
                duration_secs: 1.0,
                model: "test".into(),
                audio_path: None,
                dict_hits: 0,
                cleanup: "full".into(),
            })
            .unwrap();
        }
        // history.json = [second, first]; .bak = [first] (previous save).
        std::fs::write(s.history_path(), b"[{\"text\": \"trunc").unwrap();
        let mut fresh = test_state();
        fresh.data_dir = s.data_dir.clone();
        fresh.load_history();
        assert_eq!(fresh.history.len(), 1, "restored from .bak");
        assert_eq!(fresh.history[0].text, "first");
        assert!(
            fresh.pending_notices.iter().any(|n| n.contains("history.json")),
            "corruption must be surfaced: {:?}",
            fresh.pending_notices
        );
        let quarantined: Vec<_> = std::fs::read_dir(&s.data_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(quarantined.len(), 1, "damaged file kept aside");
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn load_settings_missing_fields_uses_defaults_not_reset() {
        let mut s = test_state();
        std::fs::create_dir_all(&s.data_dir).unwrap();
        // An old file that predates model_id/language/auto_paste/recording_mode
        // and carries a customised field: must load, not reset to defaults.
        std::fs::write(
            s.settings_path(),
            br#"{"cleanup": "light", "onboarded": true, "overlay_edge": "left", "overlay_offset": 40}"#,
        )
        .unwrap();
        s.load_settings();
        assert!(s.settings.onboarded);
        assert_eq!(s.settings.cleanup, "light");
        assert_eq!(s.settings.overlay_edge, "left");
        assert_eq!(s.settings.model_id, models::default_model_id());
        assert_eq!(s.settings.language, "auto");
        assert!(s.settings.auto_paste);
        assert_eq!(s.settings.recording_mode, "hold");
        assert!(s.pending_notices.is_empty(), "nothing was damaged");
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn load_settings_recovers_backup_and_reports_corruption() {
        let mut s = test_state();
        s.settings.cleanup = "light".into();
        s.settings.language = "de".into();
        s.save_settings().unwrap();
        s.settings.cleanup = "off".into();
        s.save_settings().unwrap(); // .bak now has cleanup=light
        std::fs::write(s.settings_path(), b"{ not json").unwrap();
        let mut fresh = test_state();
        fresh.data_dir = s.data_dir.clone();
        fresh.load_settings();
        assert_eq!(fresh.settings.cleanup, "light", "backup restored");
        assert_eq!(fresh.settings.language, "de");
        assert!(
            fresh
                .pending_notices
                .iter()
                .any(|n| n.contains("settings.json")),
            "corruption must be surfaced: {:?}",
            fresh.pending_notices
        );
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn save_settings_surfaces_write_errors() {
        // A regular file where the data dir should be makes create_dir_all fail.
        let dir = std::env::temp_dir().join(format!(
            "dictflow-test-blocked-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&dir, b"not a directory").unwrap();
        let mut s = test_state();
        s.data_dir = dir.join("data");
        let err = s.save_settings().expect_err("write must fail");
        assert!(err.contains("Could not save settings"), "{err}");
        let err = s.save_history().expect_err("write must fail");
        assert!(err.contains("Could not save history"), "{err}");
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn seed_stats_from_existing_history_once() {
        let mut s = test_state();
        s.history.push(HistoryItem {
            text: "one two three".into(),
            date_unix: 1_700_000_000,
            duration_secs: 3.0,
            model: "test".into(),
            audio_path: None,
            raw_text: "one two three".into(),
            words_out: 3,
            dict_hits: 0,
            cleanup: "full".into(),
        });
        s.seed_stats_from_history();
        assert_eq!(s.stats.lifetime_dictations, 1);
        assert_eq!(s.stats.lifetime_words, 3);
        s.seed_stats_from_history();
        assert_eq!(s.stats.lifetime_dictations, 1, "must not double-count");
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn enabled_s1_settings_migrate_to_english() {
        let mut s = test_state();
        s.settings.llm_backend = "s1_mini".into();
        s.settings.llm_enabled = true;
        s.settings.language = "auto".into();
        s.save_settings().unwrap();
        s.settings = Settings::default();
        s.load_settings();
        assert_eq!(s.settings.language, "en");
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }
}
