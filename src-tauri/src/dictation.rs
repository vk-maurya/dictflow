//! Dictation session: start/stop, live meter, transcribe, paste.

use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{Emitter, Manager, State};

use crate::audio::{
    finish_capture, install_recording, open_capture, stop_and_save_wav, take_active,
};
use crate::devices;
use crate::engine::{
    polish_cfg, run_file_transcription, run_segmented, run_transcription, segment_stt,
    SttSettings, TranscribeInput, TranscriptResult,
};
use crate::paste::{paste_target_for, paste_text, remember_paste_target};
use crate::segment_jobs::{next_take_id, SegmentSession};
use crate::segmenter::{find_vad_model, make_source};
use crate::session;
use crate::settings::{active_speech_id, truncate, NewHistory, Settings};
use crate::state::{lock_samples, lock_state, ActiveRecording, AppState};
use crate::text;

/// Everything the slow stop path needs, cloned under the state lock so the
/// lock can be dropped before the capture wait, WAV write, keyring read
/// (`polish_cfg` → `load_secrets`) and transcription run.
struct StopInputs {
    rec: ActiveRecording,
    data_dir: PathBuf,
    settings: Settings,
    transcriber: crate::engine::Transcriber,
    s1_runtime: crate::s1_runtime::S1Runtime,
}

fn take_stop_inputs(state: &Mutex<AppState>) -> Result<StopInputs, String> {
    let mut s = lock_state(state);
    s.hotkey_owned = false;
    // `transcribing` is claimed together with the swap so a second stop or a
    // start attempt sees the take as in flight immediately.
    let rec = take_active(&mut s).map_err(|e| e.to_string())?;
    s.transcribing = true;
    Ok(StopInputs {
        rec,
        data_dir: s.data_dir.clone(),
        settings: s.settings.clone(),
        transcriber: s.transcriber.clone(),
        s1_runtime: s.s1_runtime.clone(),
    })
}

/// Give up the transcription claim when stopping failed before the normal
/// `set_transcribing(app, false)` point (capture thread stuck, WAV write
/// failed, blocking task panicked).
fn release_transcribing(app: &tauri::AppHandle, state: &Mutex<AppState>) {
    lock_state(state).transcribing = false;
    let _ = app.emit(crate::events::TRANSCRIBING, false);
}

/// Everything `stop_transcribe` gathers outside the lock before the single
/// short lock section that files the result into history.
struct StopMeta {
    wav_path: PathBuf,
    duration_secs: f64,
    history_model: String,
    audio: String,
    cleanup: String,
}

#[derive(Debug, Clone, Serialize)]
struct LevelEvent {
    peak: f32,
    rms: f32,
    bins: Vec<f32>,
    elapsed: f64,
}

#[derive(Debug, Clone, Serialize)]
struct DeviceFallback {
    from: String,
    to: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CommittedEvent {
    text: String,
}

pub(crate) fn committed(text: String) -> CommittedEvent {
    CommittedEvent { text }
}

pub(crate) fn set_transcribing(app: &tauri::AppHandle, on: bool) {
    lock_state(app.state::<Mutex<AppState>>().inner()).transcribing = on;
    let _ = app.emit(crate::events::TRANSCRIBING, on);
}

pub(crate) fn emit_device_fallback(
    app: &tauri::AppHandle,
    preferred: Option<&str>,
    choice: &devices::DeviceChoice,
) {
    if choice.fell_back {
        let _ = app.emit(
            crate::events::DEVICE_FALLBACK,
            DeviceFallback {
                from: preferred.unwrap_or("").to_owned(),
                to: choice.name.clone(),
            },
        );
    }
}

/// Live peak/RMS + 19-minute warn / optional 20-minute cap. Not used for the
/// 1.5 s Setup mic test.
pub(crate) fn spawn_record_ticker(app: tauri::AppHandle) {
    spawn_segmenter(app.clone());
    tauri::async_runtime::spawn(async move {
        let mut warned = false;
        loop {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let snap = {
                let st = app.state::<Mutex<AppState>>();
                let s = lock_state(st.inner());
                if !s.recording {
                    break;
                }
                let Some(rec) = s.active.as_ref() else {
                    break;
                };
                let samples = lock_samples(&rec.samples);
                let start = samples.len().saturating_sub(1920);
                let slice = &samples[start..];
                let level = devices::level_from_samples(slice);
                let bins = devices::peak_bins(slice, devices::WAVE_BINS);
                drop(samples);
                let elapsed = rec.started_at.elapsed().as_secs_f64();
                let err = rec.stream_error.load(Ordering::SeqCst);
                let cap = s.settings.session_cap;
                (level, bins, elapsed, err, cap)
            };
            let (level, bins, elapsed, stream_err, cap) = snap;
            let _ = app.emit(
                crate::events::LEVEL,
                LevelEvent {
                    peak: level.peak,
                    rms: level.rms,
                    bins,
                    elapsed,
                },
            );
            if stream_err {
                {
                    let st: State<'_, Mutex<AppState>> = app.state();
                    let mut guard = lock_state(st.inner());
                    if guard.recording {
                        let _ = cancel_recording(&mut guard);
                    }
                }
                let _ = app.emit(crate::events::RECORDING, false);
                let _ = app.emit(
                    crate::events::DEVICE_FALLBACK,
                    DeviceFallback {
                        from: String::new(),
                        to: "stream error — take discarded".to_owned(),
                    },
                );
                break;
            }
            match session::session_tick(elapsed, warned, cap) {
                session::SessionTick::Warn => {
                    warned = true;
                    let _ = app.emit(crate::events::SESSION_WARN, ());
                }
                session::SessionTick::Cap => {
                    let st: State<'_, Mutex<AppState>> = app.state();
                    match stop_transcribe(&app, st).await {
                        Ok(msg) => log::info!("session cap: {msg}"),
                        Err(e) => log::error!("session cap stop failed: {e}"),
                    }
                    break;
                }
                session::SessionTick::None => {}
            }
        }
    });
}

/// Bundled Silero VAD model file name.
const VAD_MODEL_FILE: &str = "silero_vad.onnx";

/// Segmenting starts this long after recording begins. Takes shorter than the
/// first segment never need it, and the 1.5 s Setup mic test never builds a VAD.
const SEGMENT_START_DELAY: Duration = Duration::from_millis(2000);

/// Find a verified Silero model, or `None` (the energy detector takes over).
pub(crate) fn resolve_vad_model(app: &tauri::AppHandle, data_dir: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(res) = app.path().resource_dir() {
        candidates.push(res.join("resources").join(VAD_MODEL_FILE));
        candidates.push(res.join(VAD_MODEL_FILE));
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join(VAD_MODEL_FILE),
    );
    candidates.push(data_dir.join("models").join(VAD_MODEL_FILE));
    find_vad_model(&candidates)
}

/// Inputs for building a segment session outside the state lock. Settings are
/// snapshotted under the lock; the keyring read (`polish_cfg`) happens after
/// the lock is dropped.
struct SegmentBuild {
    rate: u32,
    settings: Settings,
    transcriber: crate::engine::Transcriber,
    data_dir: PathBuf,
}

/// While recording: cut the take at pauses and hand each piece to a background
/// worker, so most of the audio is already transcribed when the user stops.
fn spawn_segmenter(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut take_started: Option<std::time::Instant> = None;
        let mut vad_model: Option<Option<PathBuf>> = None;
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let build: Option<SegmentBuild> = {
                let st = app.state::<Mutex<AppState>>();
                let mut s = lock_state(st.inner());
                if !s.recording || !s.settings.segment_dictation {
                    break;
                }
                let Some(rec) = s.active.as_ref() else {
                    break;
                };
                let (started, rate) = (rec.started_at, rec.sample_rate);
                let has_session = rec.segments.is_some();
                let old_enough = started.elapsed() >= SEGMENT_START_DELAY;
                match take_started {
                    None => take_started = Some(started),
                    // A newer take replaced the one this task started on.
                    Some(t) if t != started => break,
                    Some(_) => {}
                }
                if has_session {
                    if let Some(rec) = s.active.as_mut() {
                        let samples = rec.samples.clone();
                        let all = lock_samples(&samples);
                        if let Some(session) = rec.segments.as_mut() {
                            session.poll(&all);
                        }
                    }
                    None
                } else if !old_enough {
                    None
                } else {
                    Some(SegmentBuild {
                        rate,
                        settings: s.settings.clone(),
                        transcriber: s.transcriber.clone(),
                        data_dir: s.data_dir.clone(),
                    })
                }
            };
            if let Some(SegmentBuild {
                rate,
                settings,
                transcriber,
                data_dir,
            }) = build
            {
                {
                    let model = vad_model
                        .get_or_insert_with(|| resolve_vad_model(&app, &data_dir))
                        .clone();
                    // Keyring read off the state lock (and off the async runtime).
                    let stt = {
                        let settings_for_cfg = settings.clone();
                        let dir_for_cfg = data_dir.clone();
                        match tokio::task::spawn_blocking(move || {
                            SttSettings::from_settings(&settings_for_cfg, &dir_for_cfg)
                        })
                        .await
                        {
                            Ok(stt) => stt,
                            Err(_) => break,
                        }
                    };
                    let cfg = stt.segment_cfg();
                    let built = tokio::task::spawn_blocking(move || {
                        let (source, label) = make_source(rate, model.as_deref());
                        let stt_fn = segment_stt(stt, transcriber, next_take_id());
                        SegmentSession::new(rate, cfg, source, label, stt_fn)
                    })
                    .await;
                    let Ok(session) = built else {
                        break;
                    };
                    let st = app.state::<Mutex<AppState>>();
                    let mut s = lock_state(st.inner());
                    let recording = s.recording;
                    match s.active.as_mut() {
                        Some(rec) if Some(rec.started_at) == take_started && recording => {
                            log::info!(
                                "dictation segmenting on ({}, min {:.0}s, hard {:.0}s)",
                                session.source_label(),
                                cfg.min_secs,
                                cfg.hard_secs
                            );
                            rec.segments = Some(session);
                        }
                        _ => {
                            session.cancel();
                            break;
                        }
                    }
                }
            }
        }
    });
}

/// Who started the live take. Only a talk-key take is owned by the hotkey
/// (a key release must not stop a UI/mic-button-started recording in hold
/// mode, and Cancel only cancels a take the talk key started).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TakeSource {
    /// UI toggle, tray item, or Ctrl+Alt+Space.
    Toggle,
    /// Talk-key edge: toggle-mode press, double-tap start, or hold press.
    Hotkey,
}

/// Start a live take and announce it: snapshot the preferred device under a
/// short lock, open the capture (cpal enumeration + up to 5 s ready wait)
/// without it, then publish the recording under a second short lock; claim
/// `hotkey_owned` for the talk key, emit device fallback, emit
/// `recording(true)`, spawn the level ticker. Shared by the UI toggle and the
/// three talk-key start paths.
pub(crate) async fn start_take(
    app: &tauri::AppHandle,
    state: &Mutex<AppState>,
    source: TakeSource,
) -> anyhow::Result<()> {
    let preferred = {
        let s = lock_state(state);
        if s.recording || s.transcribing {
            anyhow::bail!("already recording");
        }
        s.settings.audio_device.clone()
    };
    let pref = preferred.clone();
    let (choice, rec) = tokio::task::spawn_blocking(move || open_capture(pref.as_deref()))
        .await
        .map_err(|e| anyhow::anyhow!("recording start task failed: {e}"))?
        .map_err(anyhow::Error::msg)?;
    install_recording(
        &mut lock_state(state),
        rec,
        source == TakeSource::Hotkey,
    )?;
    emit_device_fallback(app, preferred.as_deref(), &choice);
    let _ = app.emit(crate::events::RECORDING, true);
    spawn_record_ticker(app.clone());
    Ok(())
}

/// Discard the live recording without transcribing, filing, or pasting
/// (SpeakType's cancel path: modifier-combo pressed mid-take).
pub(crate) fn cancel_recording(state: &mut AppState) -> anyhow::Result<()> {
    state.hotkey_owned = false;
    let (wav, _) = stop_and_save_wav(state)?;
    let _ = std::fs::remove_file(wav);
    Ok(())
}

/// Cancel the live take and tell the UI recording stopped. Used by the
/// talk-key Cancel (another key pressed) and Escape edges. Detaches the
/// capture under a short lock, then waits for the thread and discards the WAV
/// off the lock.
pub(crate) async fn cancel_take(app: &tauri::AppHandle, state: &Mutex<AppState>, reason: &str) {
    let detached = {
        let mut s = lock_state(state);
        s.hotkey_owned = false;
        take_active(&mut s).ok().map(|rec| (rec, s.data_dir.clone()))
    };
    let Some((rec, data_dir)) = detached else {
        return;
    };
    let result = tokio::task::spawn_blocking(move || cancel_detached(rec, &data_dir))
        .await
        .map_err(|e| anyhow::anyhow!("cancel task failed: {e}"))
        .and_then(|r| r.map_err(anyhow::Error::msg));
    match result {
        Ok(()) => {
            let _ = app.emit(crate::events::RECORDING, false);
            log::info!("dictation cancelled ({reason})");
        }
        Err(e) => log::error!("dictation cancel failed: {e:#}"),
    }
}

#[tauri::command]
pub(crate) async fn cancel_dictation(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
    let (rec, data_dir) = {
        let mut s = lock_state(state.inner());
        if !s.recording {
            return Err("not recording".to_owned());
        }
        s.hotkey_owned = false;
        let rec = take_active(&mut s).map_err(|e| e.to_string())?;
        // Keep the in-flight claim so a start attempt cannot slip in while
        // the capture thread winds down; cleared below.
        s.transcribing = true;
        (rec, s.data_dir.clone())
    };
    let stopped = tokio::task::spawn_blocking(move || cancel_detached(rec, &data_dir))
        .await
        .map_err(|e| format!("cancel task failed: {e}"));
    if let Err(e) = stopped {
        release_transcribing(&app, state.inner());
        return Err(e);
    }
    lock_state(state.inner()).transcribing = false;
    let _ = app.emit(crate::events::RECORDING, false);
    let _ = app.emit(crate::events::TRANSCRIBING, false);
    Ok("cancelled".to_owned())
}

/// Abandon a detached capture the same way `cancel_recording` does: stop the
/// thread, write then delete the WAV (drops any segment worker work).
fn cancel_detached(rec: ActiveRecording, data_dir: &Path) -> Result<(), String> {
    let take = finish_capture(rec, data_dir).map_err(|e| e.to_string())?;
    if let Some(finished) = take.segments {
        finished.worker.cancel();
    }
    let _ = std::fs::remove_file(take.wav_path);
    Ok(())
}

/// Build the transcription pipeline input off the state lock. Callers clone
/// the settings, data dir and S1 runtime under a short lock, then call this
/// inside their blocking task: the dictionary read and the keyring read in
/// `polish_cfg` are blocking work and must not run under the lock.
fn transcribe_input(
    wav_path: PathBuf,
    settings: &Settings,
    data_dir: &Path,
    s1_runtime: crate::s1_runtime::S1Runtime,
) -> TranscribeInput {
    TranscribeInput {
        wav_path,
        model_id: settings.model_id.clone(),
        language: settings.language.clone(),
        cleanup: settings.cleanup.clone(),
        translate: settings.translate,
        data_dir: data_dir.to_path_buf(),
        dictionary: text::load_dictionary(data_dir),
        polish: polish_cfg(settings, data_dir),
        s1_runtime,
    }
}

/// Unwrap a `spawn_blocking` transcription task: stop the transcribing flag,
/// remove the take's WAV on blank audio, and announce any cleanup fallback.
/// The caller decides what to do with an empty transcript.
fn finish_transcribe_task(
    app: &tauri::AppHandle,
    wav_path: &Path,
    result: Result<anyhow::Result<TranscriptResult>, String>,
) -> Result<TranscriptResult, String> {
    set_transcribing(app, false);
    let result = result.and_then(|r| r.map_err(|e| format!("{e:#}")));
    let result = match result {
        Ok(result) => result,
        Err(e) => {
            if devices::is_blank_audio_error(&e) {
                let _ = std::fs::remove_file(wav_path);
            }
            return Err(e);
        }
    };
    if let Some(note) = &result.cleanup_note {
        let _ = app.emit(crate::events::CLEANUP_FALLBACK, note.clone());
    }
    Ok(result)
}

pub(crate) fn last_text(state: &AppState) -> Option<String> {
    state
        .history
        .first()
        .map(|h| h.text.clone())
        .filter(|t| !t.is_empty())
}

#[tauri::command]
pub(crate) async fn toggle_recording(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
    remember_paste_target(&app);
    // One snapshot under one short lock; the 5 s capture start runs outside it.
    let (transcribing, recording) = {
        let s = lock_state(state.inner());
        (s.transcribing, s.recording)
    };
    if transcribing {
        return Err("a transcription is already in progress".to_owned());
    }
    if !recording {
        start_take(&app, state.inner(), TakeSource::Toggle)
            .await
            .map_err(|e| e.to_string())?;
        return Ok("recording… press hotkey again to transcribe".to_owned());
    }
    stop_transcribe(&app, state).await
}

/// Stop the live recording, transcribe, file it in history, and paste.
/// Shared by the UI toggle, the tray item, and the talk-key handlers.
///
/// Lock discipline: the state lock is taken only to swap out the live capture
/// and snapshot settings, again briefly to clear `transcribing`, and once more
/// to file the transcript in history. The capture wait (up to 3 s), WAV write,
/// keyring read inside `polish_cfg`, dictionary read and transcription all
/// run off the lock — and off the async runtime via `spawn_blocking`.
pub(crate) async fn stop_transcribe(
    app: &tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<String, String> {
    // 1. Short lock: detach the capture, claim `transcribing`, clone settings.
    let inputs = match take_stop_inputs(state.inner()) {
        Ok(inputs) => inputs,
        Err(e) => return Err(e),
    };
    let StopInputs {
        rec,
        data_dir,
        settings,
        transcriber,
        s1_runtime,
    } = inputs;
    let _ = app.emit(crate::events::TRANSCRIBING, true);
    let _ = app.emit(crate::events::RECORDING, false);

    // 2. Outside the lock: wait for the capture thread, clone samples, write
    //    the WAV, then load dictionary + secrets (keyring) and transcribe.
    //    STT + post-processing can take seconds — keep it off the async runtime.
    let history_model = active_speech_id(&settings);
    let cleanup = settings.cleanup.clone();
    let stop_task = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let take = finish_capture(rec, &data_dir).map_err(|e| e.to_string())?;
        let duration_secs = take.duration_secs;
        let segments = take.segments;
        let audio = take.wav_path.display().to_string();
        let input = transcribe_input(take.wav_path, &settings, &data_dir, s1_runtime);
        let wav_for_cleanup = input.wav_path.clone();
        // A segmented take only has its tail left to decode.
        let result = match segments {
            Some(finished) => run_segmented(&input, &transcriber, finished, duration_secs),
            None => run_transcription(&input, &transcriber),
        };
        Ok((result, wav_for_cleanup, duration_secs, audio))
    })
    .await;
    let (raw_result, wav_for_cleanup, duration_secs, audio) = match stop_task {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            release_transcribing(app, state.inner());
            return Err(e);
        }
        Err(e) => {
            release_transcribing(app, state.inner());
            return Err(format!("transcription task failed: {e}"));
        }
    };
    set_transcribing(app, false);
    let result = finish_transcribe_task(app, &wav_for_cleanup, Ok(raw_result))?;
    let meta = StopMeta {
        wav_path: wav_for_cleanup,
        duration_secs,
        history_model,
        audio,
        cleanup,
    };
    let text = result.text.clone();
    if text.is_empty() {
        let _ = std::fs::remove_file(&meta.wav_path);
        return Ok("nothing to paste after cleanup".to_owned());
    }

    // 3. Short lock: file into history (also saves history.json) and read the
    //    paste preferences. The JSON write stays in this section to keep the
    //    history order identical to the old single-lock path.
    let (auto_paste, saved_target) = {
        let mut s = lock_state(state.inner());
        s.push_history(NewHistory {
            text: result.text,
            raw_text: result.raw_text,
            duration_secs: meta.duration_secs,
            model: meta.history_model,
            audio_path: Some(meta.audio),
            dict_hits: result.dict_hits,
            cleanup: meta.cleanup,
        });
        (s.settings.auto_paste, s.paste_target)
    };
    let _ = app.emit(crate::events::HISTORY_UPDATED, ());
    let _ = app.emit(crate::events::COMMITTED, committed(text.clone()));

    if !auto_paste {
        return Ok(format!(
            "transcribed (auto-paste off): {}",
            truncate(&text, 160)
        ));
    }
    // Pasting must not kill the transcription if the foreground app rejects keys.
    match paste_text(app, &text, paste_target_for(app, saved_target)) {
        Ok(()) => Ok(format!("pasted: {}", truncate(&text, 80))),
        Err(e) => Ok(format!(
            "transcribed (paste failed: {e}): {}",
            truncate(&text, 160)
        )),
    }
}

/// Transcribe an audio file on disk (WAV for now — the loader reads PCM WAV;
/// mp3/video need a decoder and are a v0.3 item). Saves to history like a
/// dictation. Mirrors SpeakType's TranscribeAudioView minus drag-drop.
#[tauri::command]
pub(crate) async fn transcribe_file(
    app: tauri::AppHandle,
    state: State<'_, Mutex<AppState>>,
    path: String,
) -> Result<String, String> {
    if !Path::new(&path).is_file() {
        return Err("file not found".to_owned());
    }
    // Short lock: reserve the transcription slot and snapshot what the slow
    // work needs (file copy, dictionary + keyring read, STT, history write).
    let (data_dir, settings, transcriber, s1_runtime) = {
        let mut s = lock_state(state.inner());
        if s.recording || s.transcribing {
            return Err("finish the current recording or transcription first".to_owned());
        }
        s.transcribing = true;
        (
            s.data_dir.clone(),
            s.settings.clone(),
            s.transcriber.clone(),
            s.s1_runtime.clone(),
        )
    };
    let _ = app.emit(crate::events::TRANSCRIBING, true);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let owned = data_dir.join("recordings").join(format!("file-{stamp}.wav"));
    // Everything slow — the keyring read for segmentation config, the file
    // copy, dictionary read, `polish_cfg` (keyring) and inference — runs in
    // blocking tasks with no state lock held.
    let segmenting = if settings.segment_dictation {
        let cfg_settings = settings.clone();
        let cfg_dir = data_dir.clone();
        let cfg_app = app.clone();
        match tokio::task::spawn_blocking(move || {
            let cfg = SttSettings::from_settings(&cfg_settings, &cfg_dir).segment_cfg();
            (cfg, resolve_vad_model(&cfg_app, &cfg_dir))
        })
        .await
        {
            Ok(pair) => Some(pair),
            Err(_) => {
                release_transcribing(&app, state.inner());
                return Err("transcription task failed".to_owned());
            }
        }
    } else {
        None
    };
    let source = path;
    let wav_for_task = owned.clone();
    let task = tokio::task::spawn_blocking(move || -> Result<anyhow::Result<TranscriptResult>, String> {
        let dir = data_dir.join("recordings");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Copy into our recordings folder: playback keeps working if the
        // original moves, and the webview can load it back by file name.
        std::fs::copy(&source, &wav_for_task).map_err(|e| format!("copy audio file: {e}"))?;
        let input = transcribe_input(wav_for_task, &settings, &data_dir, s1_runtime);
        Ok(run_file_transcription(&input, &transcriber, segmenting))
    })
    .await
    .map_err(|e| format!("transcription task failed: {e}"));
    let result = finish_transcribe_task(&app, &owned, task.and_then(|r| r))?;
    if result.text.is_empty() {
        let _ = std::fs::remove_file(&owned);
        return Ok("nothing to save after cleanup".to_owned());
    }
    {
        let mut s = lock_state(state.inner());
        let model = active_speech_id(&s.settings);
        let cleanup = s.settings.cleanup.clone();
        s.push_history(NewHistory {
            text: result.text.clone(),
            raw_text: result.raw_text,
            duration_secs: result.duration_secs,
            model,
            audio_path: Some(owned.display().to_string()),
            dict_hits: result.dict_hits,
            cleanup,
        });
    }
    let _ = app.emit(crate::events::HISTORY_UPDATED, ());
    let _ = app.emit(crate::events::COMMITTED, committed(result.text.clone()));
    Ok(result.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::finish_recording;
    use crate::settings::NewHistory;
    use crate::state::test_state;

    #[test]
    fn cancel_does_not_touch_stats() {
        let mut s = test_state();
        s.push_history(NewHistory {
            text: "keep".into(),
            raw_text: "keep".into(),
            duration_secs: 1.0,
            model: "test".into(),
            audio_path: None,
            dict_hits: 0,
            cleanup: "full".into(),
        });
        assert_eq!(s.stats.lifetime_dictations, 1);
        assert_eq!(s.history.len(), 1);
        assert!(cancel_recording(&mut s).is_err());
        assert_eq!(s.stats.lifetime_dictations, 1);
        assert_eq!(s.history.len(), 1);
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    // ---- chunked dictation (group D) ----

    use crate::segment_jobs::SttFn;
    use crate::state::ActiveRecording;
    use crate::segmenter::{EnergyPauseSource, PauseSource, SegmentCfg};
    use std::sync::{atomic::AtomicBool, Arc};

    const TEST_RATE: u32 = 16_000;

    /// Speech-like tone, a digital-silence pause, then more tone.
    fn talk_pause_talk() -> Vec<f32> {
        let tone = |secs: f32| -> Vec<f32> {
            (0..(TEST_RATE as f32 * secs) as usize)
                .map(|i| (i as f32 * 0.1).sin() * 0.3)
                .collect()
        };
        let mut v = tone(1.6);
        v.extend(std::iter::repeat_n(0.0, (TEST_RATE as f32 * 0.7) as usize));
        v.extend(tone(1.6));
        v
    }

    fn recording_with_session(samples: Vec<f32>) -> ActiveRecording {
        let cfg = SegmentCfg {
            min_secs: 1.0,
            hard_secs: 3.0,
            pause_at_min_ms: 300.0,
            pause_at_hard_ms: 150.0,
        };
        let stt: SttFn = Arc::new(|_, _| Ok("hello".to_owned()));
        let source: Box<dyn PauseSource> = Box::new(EnergyPauseSource::new());
        let mut session = SegmentSession::new(TEST_RATE, cfg, source, "energy", stt);
        session.poll(&samples);
        ActiveRecording {
            samples: Arc::new(Mutex::new(samples)),
            sample_rate: TEST_RATE,
            stop: Arc::new(AtomicBool::new(false)),
            done: Arc::new(AtomicBool::new(true)),
            started_at: std::time::Instant::now(),
            stream_error: Arc::new(AtomicBool::new(false)),
            segments: Some(session),
        }
    }

    fn wav_files(state: &AppState) -> usize {
        std::fs::read_dir(state.data_dir.join("recordings"))
            .map(|d| d.filter_map(|e| e.ok()).count())
            .unwrap_or(0)
    }

    #[test]
    fn cancel_with_active_segment_session_clears_state_and_file() {
        let mut s = test_state();
        s.recording = true;
        s.active = Some(recording_with_session(talk_pause_talk()));
        cancel_recording(&mut s).expect("cancel");
        assert!(s.active.is_none());
        assert!(!s.recording);
        assert_eq!(wav_files(&s), 0, "cancelled take must not leave a wav");
        assert!(s.history.is_empty());
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn finish_recording_hands_back_segments_and_wav() {
        let mut s = test_state();
        s.recording = true;
        let samples = talk_pause_talk();
        let total = samples.len();
        s.active = Some(recording_with_session(samples));
        let take = finish_recording(&mut s).expect("finish");
        assert!(s.active.is_none());
        assert!(!s.recording);
        assert!(take.wav_path.exists());
        assert!(take.duration_secs >= 0.0);
        let finished = take.segments.expect("a pause inside the take must cut it");
        assert_eq!(finished.cuts.len(), 1);
        assert_eq!(finished.source_label, "energy");
        assert!(finished.cuts[0].index > 0 && finished.cuts[0].index < total);
        assert_eq!(finished.tail_16k.len(), total - finished.cuts[0].index);
        let results = finished.worker.finish();
        assert_eq!(results.len(), 1, "only the pre-cut piece was queued");
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn stop_and_save_wav_discards_segment_work_but_keeps_the_file() {
        let mut s = test_state();
        s.recording = true;
        s.active = Some(recording_with_session(talk_pause_talk()));
        let (wav, _) = stop_and_save_wav(&mut s).expect("stop");
        assert!(wav.exists());
        assert!(s.active.is_none());
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }

    #[test]
    fn detached_take_releases_the_state_lock_before_the_wav_is_written() {
        // The stop path is split into `take_active` (under the lock) and
        // `finish_capture` (outside it). Prove the WAV only exists after the
        // second step and that the lock is free in between.
        let mut s = test_state();
        s.recording = true;
        s.active = Some(recording_with_session(talk_pause_talk()));
        let state = Mutex::new(s);
        let rec = {
            let mut guard = lock_state(&state);
            let rec = take_active(&mut guard).expect("detach");
            assert!(!guard.recording);
            assert!(guard.active.is_none());
            rec
        };
        // Lock is released here; another caller can lock immediately while
        // the capture finishes.
        let data_dir = lock_state(&state).data_dir.clone();
        assert!(lock_state(&state).active.is_none());
        let take = finish_capture(rec, &data_dir).expect("finish");
        assert!(take.wav_path.exists());
        assert!(take.segments.is_some());
        let _ = std::fs::remove_dir_all(&lock_state(&state).data_dir);
    }

    #[test]
    fn short_take_without_a_cut_has_no_segments() {
        let mut s = test_state();
        s.recording = true;
        let samples: Vec<f32> = (0..TEST_RATE as usize / 2)
            .map(|i| (i as f32 * 0.1).sin() * 0.3)
            .collect();
        s.active = Some(recording_with_session(samples));
        let take = finish_recording(&mut s).expect("finish");
        assert!(take.segments.is_none());
        assert!(take.wav_path.exists());
        let _ = std::fs::remove_dir_all(&s.data_dir);
    }
}
