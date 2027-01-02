//! Microphone capture. cpal's `Stream` is `!Send`, so it lives on one thread.
//!
//! Device names and fallback policy are shared; WASAPI vs CoreAudio is cpal's
//! host. Error copy is platform-gated.

use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use anyhow::Context;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use tauri::State;

use crate::devices;
use crate::segment_jobs::FinishedSegments;
use crate::state::{ActiveRecording, AppState};
use crate::text;

fn device_label(dev: &cpal::Device) -> Option<String> {
    let desc = dev.description().ok()?;
    Some(devices::display_name(desc.name(), desc.extended()))
}

fn device_matches(dev: &cpal::Device, want: &str) -> bool {
    let Ok(desc) = dev.description() else {
        return false;
    };
    devices::name_matches(want, desc.name(), desc.extended())
}

pub(crate) fn default_input_name() -> Option<String> {
    device_label(&cpal::default_host().default_input_device()?)
}

fn list_input_names() -> (Vec<String>, Option<String>) {
    let host = cpal::default_host();
    let default_name = host.default_input_device().as_ref().and_then(device_label);
    let names = host
        .input_devices()
        .map(|devs| {
            let mut names = Vec::new();
            for d in devs {
                if let Some(n) = device_label(&d) {
                    if !names.iter().any(|e| e == &n) {
                        names.push(n);
                    }
                }
            }
            names
        })
        .unwrap_or_default();
    (names, default_name)
}

fn label_for_preferred(want: &str) -> Option<String> {
    let host = cpal::default_host();
    let devs = host.input_devices().ok()?;
    for d in devs {
        if device_matches(&d, want) {
            return device_label(&d);
        }
    }
    None
}

pub(crate) fn resolve_capture_device(preferred: Option<&str>) -> anyhow::Result<devices::DeviceChoice> {
    let (names, default_name) = list_input_names();
    if let Some(want) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(label) = label_for_preferred(want) {
            return Ok(devices::DeviceChoice {
                name: label,
                fell_back: false,
            });
        }
    }
    devices::choose_device(&names, default_name.as_deref(), preferred).map_err(anyhow::Error::msg)
}

pub(crate) fn open_input_named(name: &str) -> anyhow::Result<cpal::Device> {
    let host = cpal::default_host();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if device_matches(&d, name) {
                return Ok(d);
            }
        }
    }
    #[cfg(target_os = "windows")]
    let hint = "no input device found — connect a microphone and check \
                Windows Settings → Privacy & security → Microphone (allow desktop apps)";
    #[cfg(target_os = "macos")]
    let hint = "no input device found — connect a microphone and grant \
                Microphone access in System Settings → Privacy & Security → Microphone";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let hint = "no input device found — connect a microphone and check microphone permissions";
    host.default_input_device().context(hint)
}

/// Downmix interleaved multi-channel samples into `out` as mono, averaging
/// every frame of `channels` samples.
///
/// One mono sample is pushed per input frame, so the frame count and timing at
/// the device sample rate are preserved. A trailing partial frame, if the
/// callback ever delivers one, is dropped. `channels <= 1` is an identity copy
/// (the mono fast path). Samples are written straight into `out` — in the
/// capture path that is the locked recording buffer — so no temporary `Vec` is
/// allocated while the mutex is held.
///
/// Averaging (rather than summing) attenuates a stereo device by 6 dB when only
/// one channel carries signal, which can push quiet speech below
/// `SILENCE_PEAK`. This matches `text::load_wav_mono_16k`'s downmix, so the
/// capture and decode paths stay consistent; keep it in mind for hardware
/// checks with a one-channel-active USB interface or mic array.
fn downmix_into<I>(samples: I, channels: usize, out: &mut Vec<f32>)
where
    I: Iterator<Item = f32>,
{
    if channels <= 1 {
        out.extend(samples);
        return;
    }
    let mut sum = 0.0f32;
    let mut filled = 0usize;
    for sample in samples {
        sum += sample;
        filled += 1;
        if filled == channels {
            out.push(sum / channels as f32);
            sum = 0.0;
            filled = 0;
        }
    }
}

/// Convert one callback's interleaved samples to mono and push them onto the
/// locked recording buffer. Shared by the F32, I16 and U16 capture callbacks so
/// the mono fast path and the downmix path cannot drift apart.
fn append_mono<S>(out: &mut Vec<f32>, data: &[S], channels: usize, to_f32: impl Fn(&S) -> f32) {
    if channels <= 1 {
        out.extend(data.iter().map(to_f32));
    } else {
        downmix_into(data.iter().map(to_f32), channels, out);
    }
}

/// Collecting wrapper around [`downmix_into`], used by the unit tests.
#[cfg(test)]
fn downmix_interleaved<I>(samples: I, channels: usize) -> Vec<f32>
where
    I: IntoIterator<Item = f32>,
{
    let iter = samples.into_iter();
    let (lower, _) = iter.size_hint();
    let cap = if channels <= 1 { lower } else { lower / channels };
    let mut out = Vec::with_capacity(cap);
    downmix_into(iter, channels, &mut out);
    out
}

/// cpal error callback shared by every sample-format arm: log and flag the take.
fn stream_error_callback(
    flag: Arc<AtomicBool>,
) -> impl FnMut(cpal::StreamError) + Send + 'static {
    move |err| {
        log::warn!("audio stream error: {err}");
        flag.store(true, Ordering::SeqCst);
    }
}

/// Hard ceiling on one take's in-memory capture buffer, independent of the
/// `session_cap` setting: 30 minutes at the device rate. At 48 kHz mono that
/// is ~345 MB of f32; the ticker finishes the take when it is reached.
pub(crate) const MAX_CAPTURE_SECS: u64 = 30 * 60;

fn push_capped(
    dst: &mut Vec<f32>,
    cap: usize,
    limit_reached: &AtomicBool,
    data: impl Iterator<Item = f32>,
    len: usize,
) {
    let room = cap.saturating_sub(dst.len());
    if room == 0 {
        limit_reached.store(true, Ordering::SeqCst);
        return;
    }
    if len > room {
        limit_reached.store(true, Ordering::SeqCst);
    }
    dst.extend(data.take(room));
}

/// Convert one callback's interleaved samples to mono, push them onto the
/// locked recording buffer and enforce the take's hard memory ceiling.
///
/// Combines [`append_mono`]'s downmix with [`push_capped`]'s cap: the mono
/// fast path pushes straight through `push_capped`, and the multi-channel
/// path averages only complete frames and stops once `cap` mono samples are
/// buffered. `limit_reached` is flagged as soon as a callback would cross the
/// ceiling.
fn append_mono_capped<S>(
    out: &mut Vec<f32>,
    data: &[S],
    channels: usize,
    cap: usize,
    limit_reached: &AtomicBool,
    to_f32: impl Fn(&S) -> f32,
) {
    if channels <= 1 {
        push_capped(out, cap, limit_reached, data.iter().map(to_f32), data.len());
        return;
    }
    let frames = data.len() / channels;
    let room = cap.saturating_sub(out.len());
    if room == 0 {
        limit_reached.store(true, Ordering::SeqCst);
        return;
    }
    if frames > room {
        limit_reached.store(true, Ordering::SeqCst);
    }
    let take_frames = frames.min(room);
    append_mono(out, &data[..take_frames * channels], channels, to_f32);
}

fn run_capture(
    ready_tx: mpsc::Sender<Result<u32, String>>,
    samples: Arc<Mutex<Vec<f32>>>,
    stop: Arc<AtomicBool>,
    device_name: String,
    stream_error: Arc<AtomicBool>,
    limit_reached: Arc<AtomicBool>,
) {
    // NOTE: the stream MUST be returned out of this closure — if it is dropped
    // here, capture stops instantly and every recording comes back silent.
    let result = (|| -> anyhow::Result<(cpal::Stream, u32)> {
        let device = open_input_named(&device_name)?;
        let supported = device
            .default_input_config()
            .context("no default input config")?;
        // The default device config keeps the device's channel count (WASAPI
        // shared mode is commonly stereo float 48 kHz even for a mono mic).
        // The buffer, WAV writer and segmenter are all mono, so each callback
        // averages every interleaved frame down to one mono sample.
        let channels = supported.channels() as usize;
        let cap = (supported.sample_rate() as u64)
            .saturating_mul(MAX_CAPTURE_SECS)
            .min(usize::MAX as u64) as usize;

        let writer = samples.clone();
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => {
                let config: cpal::StreamConfig = supported.clone().into();
                let limit = limit_reached.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        let mut lock = writer.lock().unwrap();
                        append_mono_capped(&mut lock, data, channels, cap, &limit, |s| *s);
                    },
                    stream_error_callback(stream_error.clone()),
                    None,
                )?
            }
            cpal::SampleFormat::I16 => {
                let config: cpal::StreamConfig = supported.clone().into();
                let limit = limit_reached.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        let mut lock = writer.lock().unwrap();
                        append_mono_capped(
                            &mut lock,
                            data,
                            channels,
                            cap,
                            &limit,
                            |s| *s as f32 / i16::MAX as f32,
                        );
                    },
                    stream_error_callback(stream_error.clone()),
                    None,
                )?
            }
            cpal::SampleFormat::U16 => {
                let config: cpal::StreamConfig = supported.clone().into();
                let limit = limit_reached.clone();
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        let mut lock = writer.lock().unwrap();
                        append_mono_capped(&mut lock, data, channels, cap, &limit, |s| {
                            (*s as f32 / u16::MAX as f32) * 2.0 - 1.0
                        });
                    },
                    stream_error_callback(stream_error.clone()),
                    None,
                )?
            }
            other => anyhow::bail!("unsupported sample format: {other:?}"),
        };
        stream.play()?;
        Ok((stream, supported.sample_rate()))
    })();

    match result {
        Ok((_stream, rate)) => {
            let _ = ready_tx.send(Ok(rate));
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
            }
            // `_stream` is dropped here, releasing the microphone.
        }
        Err(e) => {
            let _ = ready_tx.send(Err(format!("{e:#}")));
        }
    }
}

pub(crate) fn start_recording(state: &mut AppState) -> anyhow::Result<devices::DeviceChoice> {
    if state.recording {
        anyhow::bail!("already recording");
    }
    state.active = None; // defensive: drop any stale session

    let preferred = state.settings.audio_device.clone();
    let choice = resolve_capture_device(preferred.as_deref())?;

    let samples: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let stream_error = Arc::new(AtomicBool::new(false));
    let limit_reached = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel();

    let t_samples = samples.clone();
    let t_stop = stop.clone();
    let t_done = done.clone();
    let t_err = stream_error.clone();
    let t_limit = limit_reached.clone();
    let t_name = choice.name.clone();
    std::thread::Builder::new()
        .name("dictflow-capture".to_owned())
        .spawn(move || {
            run_capture(ready_tx, t_samples, t_stop, t_name, t_err, t_limit);
            t_done.store(true, Ordering::SeqCst);
        })
        .context("spawn capture thread")?;

    // Block until the stream is actually playing so the first syllable isn't
    // lost — and so a missing microphone surfaces as an error, not silence.
    let sample_rate = ready_rx
        .recv_timeout(Duration::from_secs(5))
        .context("capture thread did not respond")?
        .map_err(anyhow::Error::msg)?;

    state.recording = true;
    state.active = Some(ActiveRecording {
        samples,
        sample_rate,
        stop,
        done,
        started_at: std::time::Instant::now(),
        stream_error,
        limit_reached: Some(limit_reached),
        segments: None,
    });
    Ok(choice)
}

/// A stopped recording: the saved WAV plus, when the take was segmented while
/// recording, the background worker and the tail that still needs decoding.
pub(crate) struct FinishedTake {
    pub wav_path: PathBuf,
    pub duration_secs: f64,
    pub segments: Option<FinishedSegments>,
}

/// Stop and save, discarding any segmentation work (mic tests, cancelled takes).
pub(crate) fn stop_and_save_wav(state: &mut AppState) -> anyhow::Result<(PathBuf, f64)> {
    let take = finish_recording(state)?;
    if let Some(finished) = take.segments {
        finished.worker.cancel();
    }
    Ok((take.wav_path, take.duration_secs))
}

pub(crate) fn finish_recording(state: &mut AppState) -> anyhow::Result<FinishedTake> {
    let mut rec = state.active.take().context("not recording")?;
    let session = rec.segments.take();
    state.recording = false;
    let duration_secs = rec.started_at.elapsed().as_secs_f64();
    rec.stop.store(true, Ordering::SeqCst);

    // Wait (bounded) for the capture thread to drop the stream and release
    // the microphone before reading the buffer.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !rec.done.load(Ordering::SeqCst) {
        if std::time::Instant::now() > deadline {
            anyhow::bail!("capture thread did not stop in time");
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // Move the buffer out instead of cloning it: cloning doubled peak memory
    // on long takes. The capture thread is already stopped, so nothing else
    // touches the vec.
    let samples = std::mem::take(&mut *rec.samples.lock().unwrap());
    if samples.is_empty() {
        #[cfg(target_os = "windows")]
        anyhow::bail!(
            "captured no audio from the default microphone — run the Setup \
             microphone test, and check Windows Settings → Privacy & security \
             → Microphone (allow desktop apps)"
        );
        #[cfg(target_os = "macos")]
        anyhow::bail!(
            "captured no audio from the default microphone — run the Setup \
             microphone test, and grant Microphone access in System Settings \
             → Privacy & Security → Microphone"
        );
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        anyhow::bail!("captured no audio from the default microphone — check microphone permissions");
    }
    // Each recording gets its own file so History items can play back their
    // audio (SpeakType keeps audioFileURL per item; files die with the item).
    let dir = state.data_dir.join("recordings");
    std::fs::create_dir_all(&dir).context("create recordings dir")?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let wav_path = dir.join(format!("rec-{stamp}.wav"));
    text::write_wav_mono_16k(&wav_path, &samples, rec.sample_rate)?;
    let segments = session.and_then(|s| s.finish(&samples));
    Ok(FinishedTake {
        wav_path,
        duration_secs,
        segments,
    })
}

// ---------------------------------------------------------------------------
// Microphone diagnostics + Windows settings deep-link
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AudioDeviceInfo {
    pub name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub is_default: bool,
    pub is_selected: bool,
}

/// List all input devices. Unlike macOS (per-app mic prompt), Windows guards
/// the mic with a global privacy toggle — if this comes back empty, the
/// toggle (or a missing mic) is the cause.
#[tauri::command]
pub(crate) fn get_audio_devices(state: State<'_, Mutex<AppState>>) -> Result<Vec<AudioDeviceInfo>, String> {
    let preferred = state
        .lock()
        .ok()
        .and_then(|s| s.settings.audio_device.clone());
    let host = cpal::default_host();
    let default_name = host.default_input_device().as_ref().and_then(device_label);
    let mut out = Vec::new();
    let devices = host.input_devices().map_err(|e| e.to_string())?;
    for dev in devices {
        let name = device_label(&dev).unwrap_or_else(|| "(unnamed device)".to_owned());
        let (sample_rate, channels) = dev
            .default_input_config()
            .map(|c| (c.sample_rate(), c.channels()))
            .unwrap_or((0, 0));
        let is_default = Some(&name) == default_name.as_ref();
        let is_selected = match preferred.as_deref() {
            Some(p) if !p.is_empty() => device_matches(&dev, p),
            _ => is_default,
        };
        out.push(AudioDeviceInfo {
            is_default,
            is_selected,
            name,
            sample_rate,
            channels,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MicTest {
    pub duration_secs: f64,
    pub peak: f32,
    pub samples: usize,
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Whether any audio callback fired at all. `false` with a present device
    /// points at exclusive-mode holds or a dead endpoint, not permission.
    pub callbacks: bool,
}

/// Record ~1.5 s and report the peak level without transcribing or saving
/// history — the fastest way to tell a dead mic from a broken pipeline.
#[tauri::command]
pub(crate) async fn test_microphone(state: State<'_, Mutex<AppState>>) -> Result<MicTest, String> {
    {
        let mut s = state.lock().unwrap();
        if s.recording {
            return Err("already recording — stop first".to_owned());
        }
        start_recording(&mut s).map_err(|e| e.to_string())?;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (wav, duration_secs, callbacks) = {
        let mut s = state.lock().unwrap();
        let buffered = s
            .active
            .as_ref()
            .map(|a| a.samples.lock().unwrap().len())
            .unwrap_or(0);
        let (wav, duration_secs) = stop_and_save_wav(&mut s).map_err(|e| e.to_string())?;
        (wav, duration_secs, buffered > 0)
    };
    let preferred = state
        .lock()
        .ok()
        .and_then(|s| s.settings.audio_device.clone());
    let choice = resolve_capture_device(preferred.as_deref()).ok();
    let host = cpal::default_host();
    let (device, sample_rate, channels) = choice
        .as_ref()
        .and_then(|c| {
            let d = open_input_named(&c.name).ok()?;
            let cfg = d.default_input_config().ok()?;
            Some((c.name.clone(), cfg.sample_rate(), cfg.channels()))
        })
        .or_else(|| {
            host.default_input_device().and_then(|d| {
                let name = device_label(&d)?;
                let cfg = d.default_input_config().ok()?;
                Some((name, cfg.sample_rate(), cfg.channels()))
            })
        })
        .unwrap_or(("(none)".to_owned(), 0, 0));
    let samples = text::load_wav_mono_16k(&wav).map_err(|e| format!("{e:#}"))?;
    let peak = samples.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    Ok(MicTest {
        duration_secs,
        peak,
        samples: samples.len(),
        device,
        sample_rate,
        channels,
        callbacks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_one_channel_is_identity() {
        let mono = [0.25f32, -0.5, 0.75, 0.0];
        let out = downmix_interleaved(mono.iter().copied(), 1);
        assert_eq!(out, mono);
    }

    #[test]
    fn downmix_stereo_f32_averages_frames() {
        // Two frames of [L, R] interleaved.
        let stereo = [0.8f32, 0.4, -0.6, -0.2];
        let out = downmix_interleaved(stereo.iter().copied(), 2);
        assert_eq!(out.len(), 2, "one mono sample per input frame");
        assert!((out[0] - 0.6).abs() < 1e-6);
        assert!((out[1] - (-0.4)).abs() < 1e-6);
    }

    #[test]
    fn downmix_four_channel_averages_frame() {
        // Three frames of [FL, FR, BL, BR]; timing/frame count preserved.
        let quad = [
            1.0f32, 0.0, 0.0, 0.0, // frame 0 → 0.25
            0.5, 0.5, 0.5, 0.5, // frame 1 → 0.5
            -1.0, -1.0, -1.0, -1.0, // frame 2 → -1.0
        ];
        let out = downmix_interleaved(quad.iter().copied(), 4);
        assert_eq!(out.len(), 3);
        assert!((out[0] - 0.25).abs() < 1e-6);
        assert!((out[1] - 0.5).abs() < 1e-6);
        assert!((out[2] - (-1.0)).abs() < 1e-6);
    }

    #[test]
    fn downmix_i16_stereo_after_scaling() {
        // Same scaling the I16 capture callback uses.
        let stereo: [i16; 4] = [i16::MAX, 0, i16::MIN, i16::MIN];
        let scaled = stereo
            .iter()
            .map(|s| *s as f32 / i16::MAX as f32)
            .collect::<Vec<f32>>();
        let out = downmix_interleaved(scaled.iter().copied(), 2);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.5).abs() < 1e-4, "L=+full, R=0 → +0.5");
        assert!((out[1] - (-1.0)).abs() < 1e-4, "L=R=full-negative → -1.0");
    }

    #[test]
    fn downmix_drops_trailing_partial_frame() {
        let stereo = [0.2f32, 0.4, 0.6]; // one full frame + one stray sample
        let out = downmix_interleaved(stereo.iter().copied(), 2);
        assert_eq!(out.len(), 1);
        assert!((out[0] - 0.3).abs() < 1e-6);
    }

    /// Removes its WAV file on drop, so a failing assertion or panic in a test
    /// does not leave the file behind in `temp_dir()`.
    struct TempWav(PathBuf);

    impl TempWav {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "dictflow-{label}-{}-{nanos}.wav",
                std::process::id()
            ));
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempWav {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn append_mono_f32_mono_is_copy() {
        let mut out = vec![0.5f32]; // pre-existing samples must be kept
        append_mono(&mut out, &[0.25f32, -0.5, 0.75], 1, |s| *s);
        assert_eq!(out, vec![0.5, 0.25, -0.5, 0.75]);
    }

    #[test]
    fn append_mono_f32_stereo_downmixes_in_place() {
        let mut out = vec![0.1f32];
        append_mono(&mut out, &[0.8f32, 0.4, -0.6, -0.2], 2, |s| *s);
        assert_eq!(out.len(), 3, "existing sample + one per input frame");
        assert!((out[0] - 0.1).abs() < 1e-6);
        assert!((out[1] - 0.6).abs() < 1e-6);
        assert!((out[2] - (-0.4)).abs() < 1e-6);
    }

    #[test]
    fn append_mono_i16_stereo_scales_and_downmixes() {
        let mut out = Vec::new();
        let stereo: [i16; 4] = [i16::MAX, 0, i16::MIN, i16::MIN];
        append_mono(&mut out, &stereo, 2, |s| *s as f32 / i16::MAX as f32);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.5).abs() < 1e-4, "L=+full, R=0 → +0.5");
        assert!((out[1] - (-1.0)).abs() < 1e-4, "L=R=full-negative → -1.0");
    }

    #[test]
    fn append_mono_u16_stereo_scales_and_downmixes() {
        let mut out = Vec::new();
        // u16 mid (32768) → 0.0; above mid (49152) → +0.5; max → +1.0.
        let stereo: [u16; 6] = [49_152, 32_768, 65_535, 32_768, 0, 65_535];
        append_mono(&mut out, &stereo, 2, |s| {
            (*s as f32 / u16::MAX as f32) * 2.0 - 1.0
        });
        assert_eq!(out.len(), 3);
        assert!((out[0] - 0.25).abs() < 1e-3, "+0.5 and 0 → +0.25");
        assert!((out[1] - 0.5).abs() < 1e-3, "+1.0 and 0 → +0.5");
        assert!((out[2] - 0.0).abs() < 1e-3, "-1.0 and +1.0 → 0.0");
    }

    #[test]
    fn append_mono_u16_mono_is_copy() {
        let mut out = Vec::new();
        append_mono(&mut out, &[32_768u16, 65_535], 1, |s| {
            (*s as f32 / u16::MAX as f32) * 2.0 - 1.0
        });
        assert_eq!(out.len(), 2);
        assert!(out[0].abs() < 1e-3);
        assert!((out[1] - 1.0).abs() < 1e-3);
    }

    #[test]
    fn append_mono_drops_trailing_partial_frame() {
        let mut out = Vec::new();
        append_mono(&mut out, &[0.2f32, 0.4, 0.6], 2, |s| *s);
        assert_eq!(out.len(), 1);
        assert!((out[0] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn downmixed_stereo_writes_mono_wav_at_device_rate() {
        // Simulate a 48 kHz stereo input: 4800 frames → 0.1 s of mono at 48 kHz
        // should write a 1-channel WAV that reads back as 1600 samples at 16 kHz.
        let frames = 4_800;
        let stereo: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s = (i as f32 * 0.05).sin() * 0.5;
                [s, s] // identical L/R → average equals the original mono signal
            })
            .collect();
        let mono = downmix_interleaved(stereo.iter().copied(), 2);
        assert_eq!(mono.len(), frames);

        let wav = TempWav::new("downmix-test");
        let path = wav.path();
        text::write_wav_mono_16k(path, &mono, 48_000).unwrap();
        let reader = hound::WavReader::open(path).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, 48_000);
        assert_eq!(reader.len() as usize, frames);

        let back = text::load_wav_mono_16k(path).unwrap();
        assert_eq!(back.len(), 1_600);
        // `wav` drops here and removes the file, including on assertion failure.
    }

    #[test]
    fn append_mono_capped_stereo_downmixes_and_honours_the_cap() {
        // 5 stereo frames, cap of 3 mono samples: only 3 frames kept, flagged.
        let mut out = Vec::new();
        let limit = AtomicBool::new(false);
        let stereo: [f32; 10] = [1.0, 0.0, 2.0, 0.0, 3.0, 0.0, 4.0, 0.0, 5.0, 0.0];
        append_mono_capped(&mut out, &stereo, 2, 3, &limit, |s| *s);
        assert_eq!(out, vec![0.5, 1.0, 1.5]);
        assert!(limit.load(Ordering::SeqCst), "exceeding the cap is flagged");
        // Once full, later callbacks stay at the cap and stay flagged.
        let limit2 = AtomicBool::new(false);
        append_mono_capped(&mut out, &[9.0f32, 9.0], 2, 3, &limit2, |s| *s);
        assert_eq!(out.len(), 3);
        assert!(limit2.load(Ordering::SeqCst));
    }

    #[test]
    fn append_mono_capped_mono_matches_push_capped() {
        let mut out = Vec::new();
        let limit = AtomicBool::new(false);
        append_mono_capped(&mut out, &[1.0f32, 2.0, 3.0, 4.0], 1, 3, &limit, |s| *s);
        assert_eq!(out, vec![1.0, 2.0, 3.0]);
        assert!(limit.load(Ordering::SeqCst));
    }

    #[test]
    fn append_mono_capped_ignores_a_trailing_partial_frame() {
        // 1 full stereo frame + 1 stray sample; cap of 3 is not crossed by the
        // stray sample, so the partial frame is dropped without flagging.
        let mut out = Vec::new();
        let limit = AtomicBool::new(false);
        append_mono_capped(&mut out, &[0.2f32, 0.4, 0.6], 2, 3, &limit, |s| *s);
        assert_eq!(out.len(), 1);
        assert!((out[0] - 0.3).abs() < 1e-6);
        assert!(!limit.load(Ordering::SeqCst));
    }

    #[test]
    fn push_capped_stops_at_the_limit_and_flags_it() {
        let limit = AtomicBool::new(false);
        let mut buf: Vec<f32> = Vec::new();
        push_capped(&mut buf, 5, &limit, [1.0, 2.0, 3.0].into_iter(), 3);
        assert_eq!(buf, vec![1.0, 2.0, 3.0]);
        assert!(!limit.load(Ordering::SeqCst), "under the cap is not flagged");
        push_capped(&mut buf, 5, &limit, [4.0, 5.0, 6.0, 7.0].into_iter(), 4);
        assert_eq!(buf, vec![1.0, 2.0, 3.0, 4.0, 5.0], "never grows past the cap");
        assert!(limit.load(Ordering::SeqCst), "overflowing the cap is flagged");
        // Later callbacks keep the buffer at the cap.
        push_capped(&mut buf, 5, &limit, [8.0, 9.0].into_iter(), 2);
        assert_eq!(buf.len(), 5);
    }

    #[test]
    fn max_capture_secs_is_the_same_ceiling_as_the_session_hard_cap() {
        assert_eq!(MAX_CAPTURE_SECS as f64, crate::session::HARD_CAP_SECS);
    }
}
