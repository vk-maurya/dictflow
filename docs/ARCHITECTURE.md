# Architecture

DictFlow is a Tauri v2 desktop app: Rust backend under `src-tauri/src/`
(37 files, all listed in the Modules table below) and a framework-free
TypeScript + Vite frontend under `src/` (`main.ts` dashboard, `overlay.ts`
pill, `mockPreview.ts` demo data). This document describes the code as it
exists on `master`.

## Pipeline

```
talk key / mic button / tray / overlay pill
  → capture thread (owns cpal::Stream; appends device-rate f32 samples to a shared buffer)
  → on stop: recordings/rec-<ms>.wav (16-bit PCM at the capture sample rate)
  → spawn_blocking: load WAV, downmix + resample to 16 kHz mono
  → STT engine (engine::transcribe_samples)
      ├─ Parakeet: dictflow-transcriber thread (owns sherpa-onnx OfflineRecognizer)
      ├─ Whisper:  whisper-cli[.exe] sidecar (temp seg-<tag>.wav → seg-<tag>.txt)
      └─ Cloud (opt-in): OpenAI-compatible /v1/audio/transcriptions (polish::transcribe_openai)
  → postprocess() ONCE on the raw transcript (engine.rs; see below)
  → history (JSON) + stats → clipboard + Ctrl+V (Windows enigo) / Cmd+V (macOS CGEvent) → clipboard restore
```

Chunked takes (next section) replace the single STT call with per-piece
decoding in the background; the joined raw text still goes through the same
single `postprocess()` call.

### Text pipeline — `engine::postprocess`

Order verified against `engine.rs`:

```
raw.trim()
  → rules_preprocess
      1. text::apply_command_fixes        dictionary entries whose replacement is a spoken command
      2. numbers::apply_spoken_numbers    "fifty percent" → "50%", Indian/western grouping, decimals…
      3. format::apply_offline_format     apply_spoken_commands → apply_backtrack → apply_lists
      4. email::compose_email             only when language is "en" or "auto"
           └─ matched ──► return the composed email immediately  (SHORT-CIRCUIT)
  → S1-mini: when llm_backend = "s1_mini", llm_enabled = true, and the
      English gate passes — s1_runtime.ensure + polish::polish_s1.
      On failure: set cleanup_note (emitted as dictflow://cleanup-fallback)
      and fall through to the local rules below.
  → text::apply_dictionary               after S1, so user-defined names win;
                                          dictionary is saved back when any entry hit
  → only when S1 did NOT run:
      clean::clean                       for cleanup = light | medium | full | high
      text::tidy_punctuation             for cleanup = full | high
  → text::smart_trailing_punctuation     always (also after S1 and before remote polish)
  → remote LLM polish: when want_llm and llm_backend is not "off"/"s1_mini"
      choose preset (polish_preset) → polish::polish; on empty/error set cleanup_note
      and keep the local result
  → trim → TranscriptResult { text, raw_text, duration_secs, dict_hits, cleanup_note }
```

- **Email short-circuit (explicit).** If `email::compose_email` recognises an
  email intent (English or `auto`), `postprocess` returns that layout right
  away. S1-mini, remote LLM polish, dictionary, `clean::clean`,
  `tidy_punctuation` and `smart_trailing_punctuation` are all skipped, and
  `dict_hits` is reported as `0`.
- `want_llm` is `llm_enabled` when `llm_backend == "s1_mini"`, otherwise
  `llm_enabled || cleanup in {medium, high}`. `wants_s1` additionally requires
  `transcript_is_english` (a `whatlang` check, skipped when Whisper is forced
  to English).
- When S1 succeeds, the rule cleanup (`clean`, `tidy_punctuation`) is skipped
  because S1 already normalises punctuation and fillers; when S1 is unavailable
  the rules run as the fallback.
- `raw_text` in `TranscriptResult` (saved to history) is the trimmed raw STT
  output, before any rules pass.
- `text::remove_fillers` is a legacy test-only helper; it is not part of the
  pipeline (`clean::clean` replaced it).

### Chunked dictation (transcribe while recording)

Long takes are not decoded in one blocking call. While recording, a segmenter
cuts the live audio at natural pauses and a background worker transcribes each
piece, so at stop only the last piece is left. Controlled by
`segment_dictation` (default on; Settings → "Transcribe while you talk").

```
capture buffer ──poll every 200 ms──► PauseSegmenter (20 ms frames)
                                         │  PauseSource: Silero VAD or energy
                                         ▼
                              cut at a pause  ──► resample 16 kHz ──► SegmentWorker (FIFO thread)
                                                                         │ STT per piece, retry once
stop key ──► tail piece queued ──► finish() ──► join_raw (in order) ◄────┘
          ──► postprocess() ONCE on the joined raw text ──► history / paste
```

- **VAD decides where, time is only a guardrail.** Never cut before the minimum
  segment length. After it, a pause is accepted when it is long enough for the
  current segment age (700 ms at the minimum, shrinking linearly to 250 ms at
  the hard cap). At the hard cap a forced cut lands on the quietest 100 ms of
  the last 8 s. Profiles (`SegmentCfg`): Parakeet 10 s min / 30 s cap; Whisper
  sidecar and the cloud audio API 20 s / 40 s.
- **Pause source.** Bundled Silero VAD (`resources/silero_vad.onnx`, run through
  the sherpa-onnx `VoiceActivityDetector`) is used when its size and SHA-256
  match; otherwise an adaptive energy detector takes over. A bad model file
  aborts the process through a C++ exception, so the file is verified before it
  is ever loaded. A copy in `models/silero_vad.onnx` overrides the bundled file.
- **No content skipped.** Segments are exact `[0,c1) [c1,c2) … [ck,end)` slices
  of one buffer. Cuts depend only on completed 20 ms frames, so they are the
  same however the capture callback chunks audio. The full WAV is still
  written for History and as the fallback.
- **Text pipeline runs once.** Rules, numbers, email compose, S1-mini, cleanup,
  dictionary and polish all run on the joined raw text, so "fifty" / "percent"
  split across pieces still becomes `50%`. After a forced cut only a trailing
  period is dropped from the piece (kept for `?`, `!`, `...`).
- **Failure handling.** A piece that fails twice sends the take to the old
  whole-WAV path. Pieces that are silent or "no speech" count as empty, not as
  errors; if every piece is empty the take reports blank audio. Cancel sets a
  flag so queued pieces never reach the engine.
- **Late start.** The session is installed about 2 s after recording begins
  (`SEGMENT_START_DELAY`), so the 1.5 s Setup mic test never builds a VAD. It
  catches up on the buffer in one poll.
- **Imported files** (`transcribe_file`) use the same cutter offline via
  `run_file_transcription` and copy the audio into `recordings/` as `file-<ms>.wav`.

Logs show one line per segmented take: source (`silero` or `energy`), segment
count, forced cuts, audio seconds, stop-to-text time, and per-segment STT time.

Selecting text in another app and pressing the refine shortcut (default
Option+1 / Alt+1) is a separate path: synthetic copy, the text-cleanup model
already configured under AI Models → Text cleanup, then paste over the
selection. It does not record audio and does not write history.

One saved model serves both paths. Each path has its own switch in
`settings.json`. Saving a model (`llm_backend` other than `off`) does not
turn either path on by itself.

| Key | Purpose | How it behaves |
|-----|---------|----------------|
| `llm_backend` | Which cleanup model is available | `off`, `s1_mini`, `local`, `openai_compat`, `openrouter`, or `anthropic`. `off` means neither path can call a model. |
| `llm_enabled` | Voice-to-text model cleanup | Default `false` ("Polish after every dictation" in AI Models → Text cleanup). `false` skips the model after dictation. `true` runs it after every dictation. For every backend except S1-mini, Settings → Cleanup values `medium` and `high` also run the model even when this is `false`. S1-mini runs on dictation only when this is `true`. |
| `cleanup` | Local voice-to-text rules, no model required | `off` skips them. `light` removes fillers. `full` (default) removes fillers and tidies punctuation. `medium` and `high` do that and also request the model, as above. |
| `refine_selection_key` | Grammar fix for selected text | Default `Alt+1` (Option+1 on macOS). Runs only when that shortcut is pressed. `Off` disables it. Independent of `llm_enabled`: a model can refine a selection while dictation stays rules-only, and dictation can use the model while this shortcut is `Off`. |

There is no per-take override. To skip model cleanup on voice-to-text, leave
`llm_enabled` false and set `cleanup` to `off`, `light`, or `full`. To skip
grammar refine, set `refine_selection_key` to `Off`, or do not press the
shortcut. A refine that already pasted is not undone from inside DictFlow.

Heavy work never blocks the async runtime: capture, transcription, the hotkey
poller, the overlay hover thread, and the segment worker each own a thread;
`llama-server` runs as a child process. Only `Send + Sync` handles cross into
Tauri state (`Arc<Mutex<…>>`, `Arc<AtomicBool>`, `mpsc::Sender`). Shared state
is one `Mutex<AppState>` owned by the app and passed to commands, the hotkey
loop, and the ticker as `tauri::State` / `app.state()`.

## Modules (`src-tauri/src/`)

All 37 Rust files. 44 `#[tauri::command]` functions are registered in
`main.rs`'s `generate_handler!`: `commands.rs` 36, `dictation.rs` 3,
`audio.rs` 2, `perm.rs` 2, `sys.rs` 1. `main.rs` defines none; `AppState`
lives in `state.rs`.

| File | Owns | Key notes |
|------|------|-----------|
| `main.rs` | Composition root: Tauri builder, plugins (log, dialog, fs, single-instance, autostart, global-shortcut), setup, talk-key edge loop, `generate_handler!` (44 commands), exit hooks | Talk-key loop dispatches hold / toggle / double-tap (second tap within 500 ms) and Cancel / Escape via `dictation::start_take` / `dictation::cancel_take`; utility shortcuts call `commands::paste_last` / `copy_last` or `refine::start`. Exit hooks call `hotkey::restore_globe_action` and `s1_runtime.shutdown`. No commands, no `AppState` definition. |
| `state.rs` | `AppState` (settings, history, stats, active recording, `Transcriber`, `S1Runtime`, paste target, download flags) and persistence (`settings.json`, `history.json`) | `AppState::new` builds idle state; `load_settings` normalises/migrates talk keys; `load_history` migrates v0.1 plain-text history; `push_history` caps at `HISTORY_LIMIT` (100) and updates stats; `seed_stats_from_history` runs once; `test_state`/`test_data_dir` give tests isolated state. |
| `commands.rs` | Frontend-facing `#[tauri::command]` handlers (36) plus the plain crate helpers `copy_last`, `paste_last` and `set_overlay_pose` (called from `main.rs` / `end_overlay_move`, not the frontend) | Status/models/text-model, STT catalog downloads (`download_model` streams `.part` files) and S1-mini model + llama.cpp runtime download with SHA-256/size verification and extraction (`download_verified`, `extract_runtime`), history/audio read, dictionary CRUD/import/export/presets/correction, update check, provider secrets/status, LLM/audio tests, settings get/set (validation + side effects), overlay hit-rect/drag/move, onboarding step, model delete. |
| `settings.rs` | DTOs and helpers: `Settings`, `HistoryItem`, `Status`, `ModelStatus`, `NewHistory` | Talk-key normalisation (`normalize_talk_key`, `default_talk_key`), overlay edge defaults, speech-source helpers (`active_speech_*`, `is_online_audio`, `audio_host_label`), `truncate`. |
| `dictation.rs` | Live take orchestration: `start_take`/`cancel_take` (shared by the UI toggle and all talk-key paths), record ticker, segmenter spawn, cancel, `toggle_recording`, `stop_transcribe`, `transcribe_file`; commands `cancel_dictation`, `toggle_recording`, `transcribe_file` | Ticker emits `dictflow://level` every ~80 ms and drives the 19/20-min policy; `stop_transcribe` snapshots inputs under the lock, runs STT + `postprocess` in `spawn_blocking`, pushes history, emits `history-updated` / `committed` / `cleanup-fallback`, pastes. Also `resolve_vad_model` (bundled → `models/` override). |
| `audio.rs` | cpal capture thread (`run_capture` owns `cpal::Stream`), device resolve/open, `start_recording`, `stop_and_save_wav`, `finish_recording`, commands `get_audio_devices` and `test_microphone` | Capture thread waits on a stop flag and drops the stream on exit; `finish_recording` waits up to 3 s for the thread, writes `recordings/rec-<ms>.wav`, and hands back the finished segment session. Mic test records 1.5 s and reports device, rate, channels, peak. |
| `devices.rs` | Pure device pick/fallback (`choose_device`), `AudioLevel`/`level_from_samples`, `peak_bins`, `blank_audio` gate, `is_blank_audio_error` | No cpal and no I/O: operates on `(name, extended)` strings and `&[f32]`. |
| `engine.rs` | STT routing + the text pipeline: `Transcriber` thread (owns the sherpa-onnx `OfflineRecognizer`), whisper-cli sidecar, cloud audio API; `SttSettings`, `TranscribeInput`, `PolishCfg`, `TranscriptResult`; `rules_preprocess`, `postprocess`, `transcribe_samples`, `run_transcription`, `run_segmented`, `run_file_transcription`, `segment_stt` | `polish_cfg` loads secrets; `whisper_temp_paths` builds the transient `seg-<tag>` files; `transcript_is_english` gates S1. |
| `segmenter.rs` | Pause-based cutting: `SegmentCfg` (`PARAKEET` 10/30 s, `SLOW_ENGINE` 20/40 s), `PauseSource` (Silero VAD adapter or energy detector), incremental `PauseSegmenter`, offline `plan_cuts_with`, `segments_from_cuts`, `StreamResampler` | Pure except the optional Silero adapter, which wraps sherpa-onnx `VoiceActivityDetector` and verifies the model size + SHA-256 before loading. |
| `segment_jobs.rs` | Per-take `SegmentWorker` (FIFO thread, retry once), `SegmentSession` (poll / finish / cancel), `join_raw`, `assemble`, `next_take_id`, `SttFn` injection | Silent/short pieces skip the engine; a twice-failed piece makes `assemble` return `NeedsFullPass`. All logic is testable with a stub `SttFn`. |
| `models.rs` | STT model catalog (Parakeet + Whisper): ids, names, URLs, approximate sizes, speed/accuracy scores, RAM guidance; `find`, `default_model_id`, `ModelEntry::is_downloaded` | Pure data + path helpers (`models/<id>/`). Does no downloading. |
| `text.rs` | Offline text passes + WAV helpers: dictionary load/save/apply, `apply_command_fixes`, `tidy_punctuation`, `smart_trailing_punctuation`, `load_wav_mono_16k` (downmix + linear resample), `resample_linear`, `wav_bytes_mono_16k`, `write_wav_mono_16k`, `word_count` | `remove_fillers` is legacy and test-only. Dictionary matches are whole-word (`\b`) unless disabled, case-insensitive, and count usage. |
| `clean.rs` | Token-based transcript cleanup: `clean(text, language)` → fillers, conversational repairs, destutter, V1 English gate | Pure. Gate is settings-only (`language` is `en` or `auto`; non-English is returned trimmed but otherwise untouched). No I/O or clocks. |
| `format.rs` | Spoken commands table (`apply_spoken_commands`), spoken lists (`apply_lists`), conservative backtrack (`apply_backtrack`), `apply_offline_format` | Pure. `apply_offline_format` runs commands → backtrack → lists. |
| `numbers.rs` | Spoken numbers → digits (`apply_spoken_numbers`): lexicon, scale state machine, decimals, percents, enumerations, Indian (`lakh`/`crore`) vs western grouping | Pure; saturating arithmetic, never panics on user text. |
| `email.rs` | `compose_email`: "write/send an email to X saying …" → greeting, body, closing, sign-off | Pure. Returns `None` when there is no recognised intent; caller gates to English/auto. |
| `prompts.rs` | Static system prompts (`CLEAN`, `PROFESSIONAL`, `CASUAL`, `MESSAGE`, `BULLETS`, `REFINE`) and `text(preset)` | Pure constants; single source for the default process prompt sent to the frontend. |
| `polish.rs` | Model access: API-key secrets (Windows Credential Manager; macOS `secrets.json`), URL/base helpers, presets, OpenAI/OpenRouter/Anthropic chat calls, S1-mini HTTP call, cloud STT (`transcribe_openai`), `polish`, `polish_s1`, prompt catalog | Fail-open: `polish` returns `Ok(None)` on empty output and `Err` on transport/API errors; callers fall back to local text. |
| `s1_runtime.rs` | Managed `llama-server` child process for S1-mini: free loopback port, spawn, `/health` + `/props` readiness poll, `shutdown` | Uses the binary and GGUF under `bin/llama-b11575/` and `models/s1-mini/`; binds `127.0.0.1` with a random port. |
| `text_models.rs` | S1-mini catalog and paths: `models/s1-mini/`, `bin/llama-b11575/`, pinned size/SHA-256, runtime archive specs per OS/arch, `TextModelStatus` | Pure path/validation helpers (`model_path`, `runtime_dir`, `runtime_ready`, `valid_model_size`, `valid_model_checksum`). |
| `refine.rs` | Selected-text refine: capture interpretation (`interpret_copy`), paste/restore decision (`should_paste`), `refine_selection_text`, busy gate, background `start` + `blocking_refine` | Uses `polish::polish` with the `refine` preset or `polish_s1` (structure forced to prose); emits `refining` / `refine-notice`; never writes history. |
| `hotkey/mod.rs` | Platform facade: combo talk key (`CtrlAltSpace`) via global-shortcut plugin, `TalkEdge`, `hotkey_vks` validation wrapper, utility-shortcut registration (`apply_utility_shortcuts`), `set_fn_mode` / `restore_globe_action` / `retry_macos_taps` / `talk_key_live` | The `#[cfg]` stubs are intentional so both OSes compile; do not remove them. |
| `hotkey/windows.rs` | `GetAsyncKeyState` polling thread (10 ms) for single-key talk keys, Esc detection while recording, other-key intrusion → `Cancel`, VK tables | Raw FFI; polls bare modifiers because `RegisterHotKey` cannot. |
| `hotkey/macos.rs` | CGEventTap session/HID taps, Fn/Globe handling (AppleFnUsageType save/restore, HID remap while Fn is the talk key), `talk_keys`, `set_fn_mode`, `restore_globe_action` | Needs Accessibility (and Input Monitoring to swallow Fn before the emoji panel). |
| `focus.rs` | Focus target abstraction + Windows (HWND FFI) and macOS (PID via NSWorkspace/objc2) impls: foreground handle, paste-target pick, overlay non-activating style (Windows layered/NOACTIVATE flags + DWM corner/border attributes; macOS window level + collection behavior), window region, display rects; `spawn_overlay_space_follow` and `spawn_overlay_hover_watch` | Also emits `dictflow://overlay-hover` to the overlay window every 70 ms when hover state changes. Calls into `tray` (`follow_overlay_screen`, `pointer_on_pill`) — a known `focus ↔ tray ↔ hover` coupling. |
| `hover.rs` | Overlay hit-test loop: hit rect from the overlay webview, press latch, 40 ms tick | Windows: re-asserts non-activating style + window region every ~2 s (`SetWindowRgn` already routes clicks). macOS/Linux: toggles cursor pass-through based on pointer position. |
| `overlay.rs` | Pure overlay geometry: pill constants (`PILL_W/H`, `PILL_IDLE_*`), `DockEdge`, `snap_to_edge` (kept for tests), `nearest_edge`, `map_axis`, `pose_to_xy`, `place_free*` | No window handles; unit-tested pure functions. |
| `tray.rs` | Tray icon/menu (Start/Stop dictation, Open DictFlow, Quit), hide/show main window, close-to-tray, overlay visibility and framing (`apply_overlay_visibility`, `follow_overlay_screen`), overlay drag begin/by/end, `pointer_on_pill` | Emits `dictflow://overlay-edge`; macOS main-thread hops for NSWindow calls. |
| `paste.rs` | Clipboard snapshot/restore, sentinel copy capture for refine, `paste_text` (dictation), `paste_replacing` (refine); Windows enigo Ctrl+C/V; macOS CGEvent Cmd/Ctrl+V on the main queue | Dictation paste restores the previous clipboard only if it was text; refine restores a text or image snapshot. |
| `perm.rs` | Permission status/prompt (`get_permissions`, `request_permission`), macOS TCC watcher + one-shot relaunch when the tap cannot attach | Windows reports microphone from device availability and all other grants as true. Emits `dictflow://permissions` (macOS). |
| `sys.rs` | OS Settings deep links: command `open_mic_settings` plus plain helpers `open_accessibility_settings` / `open_input_monitoring_settings` (called from `perm.rs`, not IPC); `relaunch_from_app_bundle_if_needed` for macOS dev builds | On Windows the two macOS-only helpers are no-ops; the frontend only calls `open_mic_settings` directly (permission prompts call the others from Rust). |
| `shortcuts.rs` | Shortcut string parse/format/validate (`ShortcutSpec`, `parse_shortcut`, `format_shortcut`, `is_safe_utility`, `is_talk_combo`) and defaults (`Shift+Alt+Z`, `Shift+Alt+X`, `Alt+1`) | No Tauri types; pure. |
| `onboarding.rs` | First-run wizard step machine: `OnboardStep` (Welcome → Permissions [macOS] → TalkKey → MicTest → Download → Done), `parse`, `next`, `prev`, `recommended_model_id` | Pure. |
| `session.rs` | 19-minute warning / 20-minute cap policy (`session_tick`, `WARN_SECS`, `CAP_SECS`) | Pure; the record ticker calls it. |
| `stats.rs` | Usage ledger (`stats.json`): lifetime counters + per-day buckets, `UsageStats::load/save/record`, atomic write via temp file + rename | Survives History clear-all. |
| `events.rs` | `dictflow://…` IPC event-name constants shared by every Rust emitter | Keeps names in sync with `src/main.ts` + `src/overlay.ts`; a unit test asserts the constants match the frontend listeners. |
| `fsutil.rs` | Shared file verification: `sha256_file` and `file_matches(path, bytes, sha256)` | Used by STT/S1-mini model checks, runtime extraction and the Silero VAD check. |

Known coupling: `focus ↔ tray ↔ hover` is a three-way function cycle in
production code (`focus` drives hover and space-follow via
`tray::pointer_on_pill` / `tray::follow_overlay_screen`; `hover` calls
`focus::set_window_region` / `assert_overlay_style`; `tray` calls
`hover::invalidate` / `sync_idle_region` and `dictation::toggle_recording`).
Splitting the overlay-window styling out of `focus.rs` is a tracked refactor;
not done here.

## Frontend (`src/`)

Framework-free TypeScript + Vite. Two webview entry pages are built as separate
Vite inputs: `index.html` → `src/main.ts` (window label `main`) and
`overlay.html` → `src/overlay.ts` (window label `overlay`).

- `src/main.ts` (~2,480 lines) — the dashboard window in a single file: all TS
  interfaces mirroring Rust DTOs, constant tables, formatting helpers,
  `call<T>(cmd, args)` invoke wrapper, `refresh*` loaders, action handlers,
  nine view renderers plus `renderHistoryList`, `renderView`, one `bindView`
  (all delegated listeners), and `boot`. The nine `View` values are
  `home` (Dashboard), `dictate`, `history`, `dictionary`, `stats` (Insights),
  `models` (AI Models), `setup`, `settings`, and `onboard`. The sidebar shows
  Dashboard / Dictate / History / Dictionary / Insights / AI Models, with
  Setup and Settings in the footer; `onboard` is a separate first-run shell
  that replaces the main shell until finished. AI Models has two panes:
  audio models (speech source + local catalog) and Text cleanup (S1-mini or
  remote LLM). A per-view split of `main.ts` is a planned refactor; this
  description tracks the current single-file layout.
- `src/overlay.ts` (~337 lines) — the always-on-top pill (`overlay.html`,
  `overlay.css`): `idle / recording / transcribing / refining` phase state
  machine, canvas waveform, drag-move queue, hit-rect reporting
  (`set_overlay_hit_rect`), event listeners, and a 500 ms `get_status` poll
  that reconciles the phase.
- `src/mockPreview.ts` (~241 lines) — static demo data (`mockState`,
  `mockEnabled`, `mockView`) used only when the page URL contains `?mock=1`
  (screenshots). Its shadow types are duplicated from `main.ts`.
- `src/style.css`, `src/overlay.css` — window and pill styles. Phase
  footprints (e.g. `48×11` idle, `146×20` recording) must stay in sync across
  `overlay.css`, `overlay.ts` (`HIT_SIZE`), `overlay.rs` and `tray.rs`.

No state library: module-level caches are refreshed from commands and
backend events; toasts and `logError` handle errors.

### Invoke boundary (Tauri v2)

- **Commands.** Backend handlers are `#[tauri::command] pub(crate) fn` /
  `async fn` functions registered in one `generate_handler!` list in
  `main.rs`. Owners: `commands.rs` 36, `audio.rs` 2 (`get_audio_devices`,
  `test_microphone`), `dictation.rs` 3 (`cancel_dictation`,
  `toggle_recording`, `transcribe_file`), `perm.rs` 2 (`get_permissions`,
  `request_permission`), `sys.rs` 1 (`open_mic_settings`).
- **Argument names.** Tauri v2 auto-converts JS **camelCase** argument keys
  to Rust **snake_case** command parameters (the `#[tauri::command]` macro's
  default `rename_all = "camelCase"`). E.g.
  `invoke("set_provider_secrets", { audioApiKey, llmApiKey })` binds to
  `audio_api_key` / `llm_api_key`, and
  `add_dictionary_entry { trigger, replacement, wholeWord, kind }` binds to
  `whole_word`. Command names themselves stay snake_case, and a snake_case
  key for a multi-word parameter will not match — use camelCase on the JS
  side. Optional parameters are `Option<T>` (pass `null` or omit).
- **Return values.** 30 of the 44 commands return `Result<_, String>`: `Err`
  rejects the promise and `main.ts`'s `call<T>` logs it and shows an error
  toast. 9 return a plain DTO/value (`get_status`, `get_models`,
  `get_text_model`, `get_history`, `get_stats`, `get_dictionary`,
  `get_provider_status`, `get_settings`, `get_permissions`) and 5 return `()`
  (`clear_history`, `set_overlay_hit_rect`, `set_overlay_drag`,
  `begin_overlay_move`, `move_overlay_by`).
- **DTO shape.** Rust DTO field names stay snake_case (serde default); only
  the string enums `EngineKind`, `OnboardStep`, and `DockEdge` use
  `#[serde(rename_all = "lowercase")]`. The TS interfaces in `main.ts` mirror
  the snake_case field names exactly.
- **Callers.** `main.ts` goes through `call<T>` (single error path, toast).
  `overlay.ts` calls `invoke` directly with `.catch(() => undefined)`. There
  is no shared typed IPC module yet — command names and argument keys are
  string literals at each call site. The frontend invokes 44 distinct
  commands (39 in `main.ts`, 8 in `overlay.ts`, 3 shared: `get_settings`,
  `get_status`, `toggle_recording`) — every registered command has a
  frontend caller. `copy_last`, `paste_last`, `set_overlay_pose`,
  `open_accessibility_settings` and `open_input_monitoring_settings` are
  plain crate functions called from Rust, not IPC commands.

## On-disk layout

Data directory (`app_data_dir()/dictflow`):

- Windows: `%APPDATA%\com.dictflow.app\dictflow\`
- macOS: `~/Library/Application Support/com.dictflow.app/dictflow/`

```
models/<id>/…                  # STT model: ggml-*.bin (Whisper) or encoder/decoder/joiner/tokens (Parakeet)
models/s1-mini/                # S1-mini: s1-mini-q4_k_m.gguf + LICENSE + NOTICE (optional install)
models/silero_vad.onnx         # optional override for the bundled VAD model
bin/whisper-cli[.exe]          # optional whisper.cpp sidecar (else looked up on PATH)
bin/llama-b11575/              # llama.cpp runtime for S1-mini (llama-server + .archive-sha256 marker)
downloads/                     # llama.cpp runtime archive while downloading; removed after extraction
recordings/rec-<ms>.wav        # per-dictation WAV (deleted with its history item)
recordings/file-<ms>.wav       # imported audio copied in by transcribe_file
seg-<tag>.wav, seg-<tag>.txt   # transient whisper-cli files in the data-dir root (tag = <take>-<index> or <take>-full; deleted after each call)
settings.json                  # Settings (unknown fields ignored → forward compatible)
history.json                   # HistoryItem[] (cap 100; migrates v0.1 plain-text format)
stats.json                     # usage ledger (lifetime + by_day); not wiped by Clear all
dictionary.json                # DictionaryEntry[]
secrets.json                   # API keys, macOS only (0600); Windows uses Credential Manager
```

Logs are **not** in the data directory: `tauri-plugin-log` writes to the
platform log dir (`%LOCALAPPDATA%\com.dictflow.app\logs\dictflow.log` on
Windows, `~/Library/Logs/com.dictflow.app/` on macOS), plus stdout and the
webview console.

## Events (backend → UI)

15 events, all emitted from Rust and all listened to by at least one webview
(`main.ts` listens to 13, `overlay.ts` to 8; union 15). Payloads are JSON.
Rust code emits them through the constants in `events.rs`; a unit test there
fails if the constants and the frontend listeners drift apart.

| Event | Payload | Emitted from | Notes |
|-------|---------|--------------|-------|
| `dictflow://recording` | `bool` | `main.rs`, `dictation.rs`, `commands.rs::test_audio_api` | Take started/stopped; overlay switches phase. |
| `dictflow://transcribing` | `bool` | `dictation.rs::set_transcribing` | STT in progress. |
| `dictflow://refining` | `bool` | `refine.rs` | Selection refine in progress (overlay shows Refining). |
| `dictflow://refine-notice` | `{message: string, error: bool}` | `refine.rs` | Refine outcome / error toast. |
| `dictflow://download` | `string` | `commands.rs::download_model` | "downloading <file>…" info toast for STT models. |
| `dictflow://download-progress` | `{model_id, file, received, total: number\|null}` | `commands.rs` | STT and S1-mini downloads; `file: "done"` marks completion. |
| `dictflow://history-updated` | none (`()`) | `dictation.rs` | A take or imported file was added to history. |
| `dictflow://level` | `{peak, rms, bins: number[], elapsed}` | `dictation.rs` record ticker (~80 ms) | Meter in the main window; waveform in the overlay. |
| `dictflow://committed` | `{text}` | `dictation.rs` | New final transcript; overlay returns to idle. |
| `dictflow://cleanup-fallback` | `string` (note) | `dictation.rs` | S1-mini or remote LLM failed and local rules were used; main shows an info toast. |
| `dictflow://session-warn` | none (`()`) | `dictation.rs` | 19-minute recording warning. |
| `dictflow://device-fallback` | `{from, to}` | `dictation.rs::emit_device_fallback`, `main.rs` | Preferred mic missing or capture stream error. |
| `dictflow://overlay-edge` | `string` (`top`/`bottom`/`left`/`right`) | `tray.rs::apply_overlay_visibility_inner` | Overlay re-orients to the parked edge. |
| `dictflow://overlay-hover` | `bool` | `focus.rs::spawn_overlay_hover_watch` | Sent only to the overlay window (`emit_to("overlay", …)`). |
| `dictflow://permissions` | `PermStatus {microphone, accessibility, input_monitoring, talk_key_live}` | `perm.rs::spawn_watcher` (macOS) | TCC status polled every 800 ms. |

## Key design constraints

- `cpal::Stream` and `sherpa_onnx::OfflineRecognizer` are `!Send` → each lives
  on exactly one thread for its whole life (see the stream-drop silence bug,
  fixed by returning the stream out of the builder closure). Never move them
  into `AppState` or across channels.
- Static CRT (`+crt-static`, `.cargo/config.toml`) matches sherpa-onnx's MT
  libs — never mix CRTs (LNK4098 = future heap corruption).
- Clipboard restore is best-effort and format-limited: ordinary dictation
  paste puts the previous clipboard back only when it was text; refine
  restores a text or image snapshot. Other formats (files, HTML/RTF) are not
  preserved — do not claim arbitrary clipboard formats are restored.
- `RegisterHotKey` can't do bare modifiers → single-key talk uses
  `GetAsyncKeyState` polling (raw FFI, no dependency).
- Platform stubs behind `#[cfg(target_os = …)]` in `hotkey/`, `focus.rs`,
  `hover.rs`, `paste.rs`, `perm.rs` and `tray.rs` are deliberate so the crate
  builds and passes `clippy -D warnings` on both Windows and macOS; do not
  delete the non-target arms. macOS-only code is verified by the macOS CI job
  only.
- `Mutex<AppState>` is one global lock; keep captures of what you need short
  and avoid holding it across blocking I/O (cpal enumeration, keyring, paste).
