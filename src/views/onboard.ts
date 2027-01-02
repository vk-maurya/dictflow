import { finishOnboarding } from "../lib/actions";
import { isMac } from "../lib/env";
import { esc } from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { api } from "../lib/ipc";
import { refreshAudioDevices } from "../lib/loaders";
import { hotkeySelectOptions, MODE_OPTIONS, optionTags } from "../lib/options";
import { state } from "../lib/store";
import { permRow, progressHtml } from "../lib/ui";
import type { OnboardStep } from "../types";

export function render(): string {
  const { audioDevices, micTest, micTesting, models, onboardStep, perms, settings, status } = state;
  const recId = status?.recommended_model || "parakeet-v3";
  const rec = models.find((m) => m.id === recId);
  const recReady = Boolean(rec?.downloaded);
  const recDl = state.dlBars[recId];
  const hotkeyOpts = optionTags(hotkeySelectOptions(settings?.hotkey_key), settings?.hotkey_key);
  const modeOpts = optionTags(MODE_OPTIONS, settings?.recording_mode);
  const devices =
    audioDevices === null
      ? `<p class="muted">Click Refresh to list microphones.</p>`
      : audioDevices.length === 0
        ? `<p class="muted">No input devices — check the ${isMac ? "macOS System Settings → Privacy &amp; Security → Microphone" : "Windows Settings → Privacy &amp; security → Microphone"} toggle.</p>`
        : audioDevices
            .map(
              (d) => `<button class="dict-row device-pick${d.is_selected ? " selected" : ""}" data-pick-mic="${esc(d.name)}"><div class="dict-rule"><b>${esc(d.name)}</b></div>${d.is_selected ? `<span class="badge">selected</span>` : ""}</button>`
            )
            .join("");
  const verdict = !micTest
    ? ""
    : micTest.peak > 0.02
      ? `<p style="color:var(--green)">Heard you on <b>${esc(micTest.device)}</b>.</p>`
      : `<p style="color:var(--amber)">Mic opened but peak was low — unmute and try again.</p>`;
  let body = "";
  if (onboardStep === "welcome") {
    body = `<h1>Welcome to DictFlow</h1>
      <p class="page-sub">Hold a key, speak, and polished text lands in whichever app has focus. After you download a speech model, nothing leaves this PC.</p>
      <div class="card"><p>${
        isMac
          ? "A few quick steps: enable macOS permissions, pick a talk key, test the mic, download the recommended model. You can skip any of them."
          : "Four quick steps: pick a talk key, test the mic, download the recommended model. You can skip any of them."
      }</p></div>`;
  } else if (onboardStep === "talkkey") {
    body = `<h1>Talk key</h1>
      <p class="page-sub">${
        isMac
          ? "Fn / Globe is the macOS default — it never types a character. Hold to talk, release to paste. Fn + Ctrl is a good alternative if Fn is already used for system dictation."
          : "Right Ctrl is the safest default — it never types a character. Hold to talk, release to paste."
      }</p>
      <div class="card">
        <div class="set-row"><div><b>Key</b></div><select id="on-hotkey">${hotkeyOpts}</select></div>
        <div class="set-row"><div><b>Mode</b></div><select id="on-mode">${modeOpts}</select></div>
      </div>`;
  } else if (onboardStep === "permissions") {
    body = `<h1>Permissions</h1>
      <p class="page-sub">Microphone to hear you. Accessibility for the global Fn key and Cmd+V paste — the same pair SpeakType asks for. Click Enable, allow the prompt, and toggle <b>DictFlow</b> in the list (not Terminal).</p>
      <div class="card">
        ${permRow("microphone", "Microphone", "Required to capture your voice.", !!perms?.microphone)}
        ${permRow("accessibility", "Accessibility", "Required for Fn and paste. DictFlow must appear in the Accessibility app list.", !!perms?.accessibility)}
        ${isMac ? permRow("input_monitoring", "Input Monitoring", "Required for Fn / Globe so macOS does not open the emoji panel.", !!perms?.input_monitoring) : ""}
        ${perms?.talk_key_live ? `<p style="color:var(--green);margin:8px 0 0">Talk key is live. Continue when you are ready.</p>` : perms?.accessibility ? `<p class="muted" style="margin:8px 0 0">Accessibility granted — attaching the talk key…</p>` : ""}
      </div>`;
  } else if (onboardStep === "mictest") {
    const micHint = isMac
      ? "macOS prompts for microphone access automatically on first use."
      : "Windows uses one global toggle: Settings → Privacy &amp; security → Microphone → Let desktop apps access your microphone.";
    body = `<h1>Microphone</h1>
      <p class="page-sub">${micHint}</p>
      <div class="card">
        <div class="row" style="margin-bottom:12px">
          <button class="small" id="mic-refresh">Refresh devices</button>
          <button class="small" id="mic-open-settings">Open microphone settings</button>
          <button class="small" id="mic-test" ${micTesting ? "disabled" : ""}>${micTesting ? "Testing… speak now" : "Test microphone (1.5s)"}</button>
        </div>
        ${verdict}${devices}
      </div>`;
  } else {
    const progress = recDl ? progressHtml(recId, recDl.file, recDl.pct, false) : "";
    body = `<h1>Speech model</h1>
      <p class="page-sub">Parakeet v3 is the recommended all-rounder (~670 MB, 25 languages). After this, dictation is fully offline.</p>
      <div class="card">
        <div class="model-name">${esc(rec?.name ?? recId)}</div>
        <p class="muted">${esc(rec?.essence ?? "Best all-rounder")} • ${esc(rec?.size_label ?? "~670 MB")}</p>
        ${progress}
        <div class="row" style="margin-top:12px">
          ${recReady ? `<span class="muted">Ready on disk.</span>` : recDl
            ? `<button class="ghost small" data-cancel-dl="${recId}">Cancel</button>`
            : `<button class="small" data-dl="${recId}">Download recommended</button>`}
        </div>
      </div>`;
  }
  const back = onboardStep === "welcome" ? "" : `<button class="ghost" id="on-back">Back</button>`;
  const nextLabel =
    onboardStep === "download" ? (recReady ? "Finish" : "Skip and finish") : "Continue";
  return `<div class="onboard">
    ${body}
    <div class="row onboard-nav">${back}
      <button class="ghost" id="on-skip">Skip setup</button>
      <button id="on-next">${nextLabel}</button>
    </div>
  </div>`;
}

export function bind(): void {
  // Permission, microphone-picker and microphone-test controls are shared with
  // Setup and bound globally in main.ts.
  const onHotkey = document.getElementById("on-hotkey") as HTMLSelectElement | null;
  const onMode = document.getElementById("on-mode") as HTMLSelectElement | null;
  const saveOnboardTalk = async () => {
    if (!state.settings || !onHotkey || !onMode) return;
    const res = await api.setSettings({
      ...state.settings, hotkey_key: onHotkey.value, recording_mode: onMode.value,
    });
    if (res) state.settings = res;
  };
  onHotkey?.addEventListener("change", saveOnboardTalk);
  onMode?.addEventListener("change", saveOnboardTalk);

  (document.getElementById("on-skip") as HTMLButtonElement | null)?.addEventListener("click", finishOnboarding);
  (document.getElementById("on-back") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const next = await api.onboardStep(state.onboardStep, true);
    if (next && next !== "done") state.onboardStep = next as OnboardStep;
    rerenderView();
  });
  (document.getElementById("on-next") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    if (state.onboardStep === "talkkey") await saveOnboardTalk();
    const next = await api.onboardStep(state.onboardStep, false);
    if (!next || next === "done") {
      await finishOnboarding();
      return;
    }
    state.onboardStep = next as OnboardStep;
    if (state.onboardStep === "mictest" && !state.audioDevices) await refreshAudioDevices();
    rerenderView();
  });
}
