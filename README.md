# DictFlow

Offline voice dictation for Windows 10/11 and macOS (Apple Silicon).
Hold a key, speak, release —
text lands in whatever app has focus.

Your voice stays on your machine. Your words go wherever you type.
Nothing leaves your PC unless you turn on an optional online model.

![DictFlow](assets/screenshot.png)

**Latest:** [v0.3.2](https://github.com/vk-maurya/dictflow/releases/tag/v0.3.2)

## Download

| File | Use this when |
|---|---|
| [DictFlow_0.3.2_x64-setup.exe](https://github.com/vk-maurya/dictflow/releases/download/v0.3.2/DictFlow_0.3.2_x64-setup.exe) | Windows installer (recommended). Start Menu, current-user install, uninstall. |
| [DictFlow_0.3.2_x64_en-US.msi](https://github.com/vk-maurya/dictflow/releases/download/v0.3.2/DictFlow_0.3.2_x64_en-US.msi) | Windows MSI, for managed or silent installs. |
| [DictFlow_0.3.2_aarch64.dmg](https://github.com/vk-maurya/dictflow/releases/download/v0.3.2/DictFlow_0.3.2_aarch64.dmg) | macOS (Apple Silicon) disk image. |

[All releases](https://github.com/vk-maurya/dictflow/releases)

The builds are unsigned, so Windows SmartScreen may warn. Choose
**More info → Run anyway**. On macOS, clear the quarantine flag after
installing (`xattr -dr com.apple.quarantine DictFlow.app`) or right-click →
Open on first launch.

Settings, models, and history live in
`%APPDATA%\com.dictflow.app\dictflow` (Windows) or the app data dir (macOS).

## First run

1. Download the installer (Windows) or the .dmg (macOS) above.
2. Open DictFlow. Allow the microphone if Windows asks
   (Settings → Privacy & security → Microphone → desktop apps).
3. Open **AI Models** and download **Parakeet TDT 0.6B v3** (~670 MB, one time).
4. Click into any text field (browser, editor, chat).
5. Hold the talk key, speak, release. Text is pasted into the focused app.

Default talk key is **Right Ctrl**. Change it in **Settings** to Left Ctrl,
Scroll Lock, F9, or Ctrl+Alt+Space. Hold-to-talk or toggle.

Confirm the mic in **Setup** if a take is silent.

## What you get

- **Offline by default** — Parakeet runs in-process. After the model
  download, dictation does not need the network. No account, no telemetry.
- **Two local engines** — Parakeet Ultra 0.6B / TDT 0.6B v3 (25
  languages) and v2 (English); Whisper tiny/base/small via an optional whisper.cpp sidecar.
- **Optional online** — OpenAI-compatible speech (for example Groq) and an
  optional LLM polish pass. API keys stay in Windows Credential Manager.
- **Talk key** — hold or toggle; cancel with Esc or another key while held.
- **Cleanup** — dictionary snippets, spoken punctuation, filler-word cleanup,
  smart trailing punctuation. With the cleanup model on, S1-mini runs fully
  on-device: punctuation, capitalization, fillers, and list structure.
- **Spoken numbers and symbols** — comma-separated number lists become digits
  ("one, two, three, four" → "1, 2, 3, 4"), and "at the rate" becomes `@`,
  so "ABC at the rate gmail.com" dictates as "ABC@gmail.com".
- **Refine selection** — select text anywhere, press **Alt+1**, and it is
  rephrased by the cleanup model and pasted back in place. Also re-dictate
  the last take with **Shift+Alt+Z** (paste) and **Shift+Alt+X** (copy).
- **App** — Dashboard, Dictate, History (with playback), Dictionary,
  Insights, AI Models, Setup, Settings. Tray icon, auto-start, update check.

## Permissions

- **Microphone** — Windows Settings → Privacy & security → Microphone →
  *Let desktop apps access your microphone*. Use **Setup** to test devices.
- **Auto-paste** — no extra grant on Windows (no Accessibility prompt).

## Build from source

For contributors. End users can skip this and use the downloads above.
Full environment notes: [docs/BUILD.md](docs/BUILD.md).

```powershell
npm install
npm run tauri dev
```

Then download Parakeet v3 in **AI Models** and hold the talk key.

Release build:

```powershell
# Windows (installer + portable)
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
```

```bash
# macOS, Apple Silicon (.app + .dmg, ad-hoc signed)
bash scripts/build-macos.sh
```

## Documentation

- [docs/BUILD.md](docs/BUILD.md) — toolchain, daily commands, troubleshooting
- [docs/RELEASE.md](docs/RELEASE.md) — versioning and GitHub releases
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — pipeline, threads, storage

## Project layout

```
src/                 # Web UI (TypeScript + Vite, no framework)
  main.ts            # dashboard window (all views)
  overlay.ts         # floating pill window
src-tauri/           # Rust backend (Tauri v2)
  src/main.rs        # app setup, plugins, talk-key loop (no commands)
  src/commands.rs    # Tauri command handlers (most of the IPC surface)
  src/state.rs       # AppState (settings, history, stats, active recording)
  src/dictation.rs   # start/stop, transcribe, history, paste
  src/engine.rs      # STT routing + text pipeline (postprocess)
  src/models.rs      # model catalog (both engines)
assets/              # screenshot, logo source (logo-512.png)
scripts/             # build-windows.ps1, build-macos.sh, package-portable.ps1, clean-dev.ps1
docs/                # build / release / architecture notes
```

For the full module map (all 37 Rust files), the text pipeline, the events,
and the on-disk layout, see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Before a PR: `npm run build`,
`cargo clippy --manifest-path src-tauri/Cargo.toml -- -D warnings`,
and `cargo test --manifest-path src-tauri/Cargo.toml`.

## License

MIT — see [LICENSE](LICENSE).
