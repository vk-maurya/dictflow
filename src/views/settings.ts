import { enable as autostartEnable, disable as autostartDisable, isEnabled as autostartIsEnabled } from "@tauri-apps/plugin-autostart";
import { activeSpeech } from "../lib/derive";
import { isMac } from "../lib/env";
import { esc } from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { api } from "../lib/ipc";
import { refreshModels, refreshStatus } from "../lib/loaders";
import {
  CLEANUPS,
  hotkeySelectOptions,
  LANGUAGES,
  MODE_OPTIONS,
  optionTags,
  OVERLAY_EDGES,
  refineKeyOptions,
  UTILITY_KEYS,
} from "../lib/options";
import { state } from "../lib/store";
import { toast } from "../lib/toast";
import type { Settings } from "../types";

export function render(): string {
  const settings = state.settings;
  if (!settings) return `<div class="empty">Loading…</div>`;
  const speech = activeSpeech();
  const modelOpts =
    (speech.online
      ? `<option value="__online__" selected>Online · ${esc(speech.name)} (${esc(speech.engineLabel)})</option>`
      : "") +
    state.models
      .map(
        (m) =>
          `<option value="${m.id}" ${!speech.online && m.id === settings.model_id ? "selected" : ""}>${esc(m.name)} (${m.engine})${m.downloaded ? "" : " — not downloaded"}</option>`
      )
      .join("");
  const langOpts = optionTags(LANGUAGES, settings.language);
  const llmReady =
    settings.llm_backend !== "off" &&
    (settings.llm_backend !== "s1_mini" || settings.llm_enabled);
  const cleanupOpts = optionTags(CLEANUPS, settings.cleanup) +
    `<option value="medium" ${settings.cleanup === "medium" ? "selected" : ""} ${llmReady ? "" : "disabled"}>Medium — LLM clean${llmReady ? "" : " (set Models → LLM)"}</option>
     <option value="high" ${settings.cleanup === "high" ? "selected" : ""} ${llmReady ? "" : "disabled"}>High — LLM professional${llmReady ? "" : " (set Models → LLM)"}</option>`;
  const hotkeyOpts = optionTags(hotkeySelectOptions(settings.hotkey_key), settings.hotkey_key);
  const modeOpts = optionTags(MODE_OPTIONS, settings.recording_mode);
  const micOpts = `<option value="" ${!settings.audio_device ? "selected" : ""}>${isMac ? "System default" : "Windows default"}</option>` +
    (state.audioDevices ?? [])
      .map((d) => `<option value="${esc(d.name)}" ${settings.audio_device === d.name ? "selected" : ""}>${esc(d.name)}${d.is_default ? " (default)" : ""}</option>`)
      .join("");
  const edgeOpts = optionTags(OVERLAY_EDGES, settings.overlay_edge);
  const pasteOpts = optionTags(UTILITY_KEYS, settings.paste_last_key);
  const copyOpts = optionTags(UTILITY_KEYS, settings.copy_last_key);
  const refineOpts = optionTags(refineKeyOptions(settings.refine_selection_key), settings.refine_selection_key);
  return `
    <h1>Settings</h1>
    <p class="page-sub">Everything stays on this PC. No accounts, no telemetry.</p>
    <div class="card"><h3>Transcription</h3>
      <div class="set-row"><div><b>Model</b><div class="desc">${
        speech.online
          ? `Speech uses <b>${esc(speech.name)}</b> via ${esc(speech.engineLabel)}. Pick a local model below to switch back.`
          : `Currently <b>${esc(speech.name)}</b>. Parakeet v3 is the best all-rounder; Whisper needs its binary (below).`
      }</div></div>
        <select id="set-model">${modelOpts}</select></div>
      <div class="set-row"><div><b>Language</b><div class="desc">Whisper source language. Parakeet v3 auto-detects.</div></div>
        <select id="set-lang">${langOpts}</select></div>
      <div class="set-row"><div><b>Auto-paste</b><div class="desc">Type the result into the focused app via ${isMac ? "Cmd+V" : "Ctrl+V"} right after transcribing.</div></div>
        <input type="checkbox" id="set-paste" ${settings.auto_paste ? "checked" : ""}></div>
      <div class="set-row"><div><b>Cleanup</b><div class="desc">None / Light / Full are local rules. Medium and High need an LLM (Models → LLM, coming next).</div></div>
        <select id="set-cleanup">${cleanupOpts}</select></div>
      <div class="set-row"><div><b>Translate to English</b><div class="desc">Whisper only, needs a non-Auto language. Parakeet v3 hears 25 languages as-is.</div></div>
        <input type="checkbox" id="set-translate" ${settings.translate ? "checked" : ""}></div>
    </div>
    <div class="card"><h3>Talk key</h3>
      <div class="set-row"><div><b>Key</b><div class="desc">${isMac ? `<b>Fn / Globe</b> is the macOS default. While DictFlow is open it takes that key: dictation starts and the emoji panel stays closed. Quitting DictFlow puts the previous Globe action back. Allow Input Monitoring if macOS asks. Other single-key options never interfere with typing.` : `Right Ctrl is the safest default. Left Ctrl works but Ctrl+C/S/V briefly opens then discards the mic.`}</div></div>
        <select id="set-hotkey">${hotkeyOpts}</select></div>
      <div class="set-row"><div><b>Mode</b><div class="desc">${isMac ? `<b>Hold</b>: hold to record, release to stop. <b>Tap toggle</b>: tap once to start, tap again to stop. <b>Double-tap</b> (Fn only): double-tap to start continuous dictation, tap once to stop — exactly like Apple dictation.` : `Hold: press-and-hold to record, release to transcribe. Toggle: press to start, press again to stop.`}</div></div>
        <select id="set-mode">${modeOpts}</select></div>
    </div>
    <div class="card"><h3>Microphone</h3>
      <div class="set-row"><div><b>Input device</b><div class="desc">Leave as ${isMac ? "system" : "Windows"} default, or pin a headset. If that device is unplugged, the next take falls back automatically.</div></div>
        <select id="set-mic">${micOpts}</select></div>
    </div>
    <div class="card"><h3>Overlay &amp; shortcuts</h3>
      <div class="set-row"><div><b>Floating pill</b><div class="desc">Always-on-top meter. Click to start or stop. Drag it anywhere on the screen.</div></div>
        <input type="checkbox" id="set-overlay" ${settings.overlay_enabled ? "checked" : ""}></div>
      <div class="set-row"><div><b>Dock edge</b><div class="desc">Optional. Choosing an edge parks the pill there. Dragging it again leaves it where you drop it.</div></div>
        <select id="set-edge">${edgeOpts}</select></div>
      <div class="set-row"><div><b>Paste last</b><div class="desc">Wispr default is Shift+Alt+Z. Pastes the newest transcript into the focused app.</div></div>
        <select id="set-paste-last">${pasteOpts}</select></div>
      <div class="set-row"><div><b>Copy last</b><div class="desc">Wispr default is Shift+Alt+X. Copies without pasting.</div></div>
        <select id="set-copy-last">${copyOpts}</select></div>
      <div class="set-row"><div><b>Refine selection</b><div class="desc">Select text in any app, then press this shortcut. DictFlow rewrites it with the model from Models → Text cleanup and pastes over the selection. Default is ${isMac ? "Option+1" : "Alt+1"}.</div></div>
        <select id="set-refine">${refineOpts}</select></div>
      <div class="set-row"><div><b>20-minute cap</b><div class="desc">Always warns at 19 minutes. Turn this on to auto-finish (keep) the take at 20, matching Wispr. Off = unlimited.</div></div>
        <input type="checkbox" id="set-cap" ${settings.session_cap ? "checked" : ""}></div>
      <div class="set-row"><div><b>Transcribe while you talk</b><div class="desc">Cuts long dictation at natural pauses and transcribes each piece in the background, so the text appears sooner after you stop. Nothing is skipped. Turn off to transcribe the whole take at once.</div></div>
        <input type="checkbox" id="set-segment" ${settings.segment_dictation !== false ? "checked" : ""}></div>
    </div>
    <div class="card"><h3>Storage & engine</h3>
      <div class="set-row"><div><b>Data folder</b><div class="desc"><code>${esc(state.status?.data_dir ?? "")}</code></div></div></div>
      <div class="set-row"><div><b>Whisper binary</b><div class="desc">${
        state.status?.whisper_binary ? `<code>${esc(state.status.whisper_binary)}</code>` : "Not found — Parakeet works without it."
      }</div></div></div>
    </div>
    <div class="card"><h3>About</h3>
      <div class="set-row"><div><b>Version</b><div class="desc">DictFlow ${esc(state.status?.version ?? "")} — MIT open source, 100% offline.</div></div>
        <button class="small ghost" id="check-updates">Check for updates</button></div>
      <div class="set-row"><div><b>Launch at Login</b><div class="desc">Launch minimized to the tray at login.</div></div>
        <input type="checkbox" id="set-autostart"></div>
    </div>`;
}

export function bind(): void {
  const sm = document.getElementById("set-model") as HTMLSelectElement | null;
  const sl = document.getElementById("set-lang") as HTMLSelectElement | null;
  const sp = document.getElementById("set-paste") as HTMLInputElement | null;
  const sc = document.getElementById("set-cleanup") as HTMLSelectElement | null;
  const st = document.getElementById("set-translate") as HTMLInputElement | null;
  const sk = document.getElementById("set-hotkey") as HTMLSelectElement | null;
  const smo = document.getElementById("set-mode") as HTMLSelectElement | null;
  const smic = document.getElementById("set-mic") as HTMLSelectElement | null;
  const sov = document.getElementById("set-overlay") as HTMLInputElement | null;
  const sedge = document.getElementById("set-edge") as HTMLSelectElement | null;
  const spl = document.getElementById("set-paste-last") as HTMLSelectElement | null;
  const scl = document.getElementById("set-copy-last") as HTMLSelectElement | null;
  const srf = document.getElementById("set-refine") as HTMLSelectElement | null;
  const scap = document.getElementById("set-cap") as HTMLInputElement | null;
  const sseg = document.getElementById("set-segment") as HTMLInputElement | null;
  const saveSettings = async () => {
    if (!state.settings || !sm || !sl || !sp || !sc || !st || !sk || !smo) return;
    const pickLocal = sm.value && sm.value !== "__online__";
    const next: Settings = {
      ...state.settings,
      model_id: pickLocal ? sm.value : state.settings.model_id,
      audio_backend: pickLocal ? "local" : state.settings.audio_backend,
      language: sl.value,
      auto_paste: sp.checked,
      cleanup: sc.value,
      translate: st.checked,
      hotkey_key: sk.value,
      recording_mode: smo.value,
      audio_device: smic?.value ? smic.value : null,
      overlay_enabled: sov?.checked ?? state.settings.overlay_enabled,
      overlay_edge: sedge?.value ?? state.settings.overlay_edge,
      overlay_free: (sedge?.value ?? state.settings.overlay_edge) !== state.settings.overlay_edge
        ? false
        : state.settings.overlay_free,
      paste_last_key: spl?.value ?? state.settings.paste_last_key,
      copy_last_key: scl?.value ?? state.settings.copy_last_key,
      refine_selection_key: srf?.value ?? state.settings.refine_selection_key ?? "Alt+1",
      session_cap: scap?.checked ?? state.settings.session_cap,
      segment_dictation: sseg?.checked ?? state.settings.segment_dictation,
    };
    const res = await api.setSettings(next);
    if (res) {
      state.settings = res;
      await refreshModels();
      await refreshStatus();
      rerenderView();
    }
  };
  sm?.addEventListener("change", saveSettings);
  sl?.addEventListener("change", saveSettings);
  sp?.addEventListener("change", saveSettings);
  sc?.addEventListener("change", saveSettings);
  st?.addEventListener("change", saveSettings);
  sk?.addEventListener("change", saveSettings);
  smo?.addEventListener("change", saveSettings);
  smic?.addEventListener("change", saveSettings);
  sov?.addEventListener("change", saveSettings);
  sedge?.addEventListener("change", saveSettings);
  spl?.addEventListener("change", saveSettings);
  scl?.addEventListener("change", saveSettings);
  srf?.addEventListener("change", saveSettings);
  scap?.addEventListener("change", saveSettings);
  sseg?.addEventListener("change", saveSettings);

  const sa = document.getElementById("set-autostart") as HTMLInputElement | null;
  if (sa) {
    autostartIsEnabled()
      .then((v) => {
        sa.checked = v;
      })
      .catch(() => undefined);
    sa.addEventListener("change", async () => {
      try {
        if (sa.checked) await autostartEnable();
        else await autostartDisable();
        toast(sa.checked ? `DictFlow will start with ${isMac ? "macOS" : "Windows"}` : "Auto-start off", "success");
      } catch (e) {
        toast(`${e}`, "error");
        sa.checked = !sa.checked;
      }
    });
  }
  (document.getElementById("check-updates") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const u = await api.checkForUpdates();
    if (!u) return;
    if (!u.configured) toast("Update check isn't wired to a repo yet (see docs/RELEASE.md)", "info");
    else if (u.available) toast(`Update available: ${u.latest} — ${u.url}`, "success");
    else toast(`You're on the latest version (${u.current})`, "success");
  });
}
