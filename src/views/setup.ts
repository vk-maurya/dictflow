import { activeSpeech } from "../lib/derive";
import { isMac } from "../lib/env";
import { esc } from "../lib/format";
import { navigate } from "../lib/hooks";
import { ico } from "../lib/icons";
import { state } from "../lib/store";
import { permRow } from "../lib/ui";

export function render(): string {
  const { audioDevices, micTest, micTesting, perms, settings, status } = state;
  const soundSettingsLabel = isMac ? "System Settings → Sound" : "Windows Sound settings";
  const devRows =
    audioDevices === null
      ? `<div class="empty">Click Refresh to list microphones.</div>`
      : audioDevices.length === 0
        ? `<div class="empty">No input devices found — ${isMac
            ? "grant Microphone access in System Settings → Privacy &amp; Security → Microphone, then click Refresh."
            : "check the Windows microphone privacy toggle below."}</div>`
        : audioDevices
            .map(
              (d) => `<button class="dict-row device-pick${d.is_selected ? " selected" : ""}" data-pick-mic="${esc(d.name)}"><div class="dict-rule"><b>${esc(d.name)}</b>
                <span class="muted"> — ${d.sample_rate ? `${(d.sample_rate / 1000).toFixed(1)} kHz, ${d.channels}ch` : "unavailable"}</span></div>
                ${d.is_selected ? `<span class="badge">selected</span>` : d.is_default ? `<span class="badge">default</span>` : ""}</button>`
            )
            .join("");
  const verdict = !micTest
    ? ""
    : !micTest.callbacks
      ? `<p style="color:var(--amber)">Stream opened on <b>${esc(micTest.device)}</b> but zero audio frames arrived. Likely: another app holds the mic exclusively (quit voice apps, retest), or the default endpoint is dead — pick a working mic in ${soundSettingsLabel}.</p>`
      : micTest.peak > 0.02
        ? `<p style="color:var(--green)">Microphone working — <b>${esc(micTest.device)}</b> at ${(micTest.sample_rate / 1000).toFixed(1)} kHz, peak ${(micTest.peak * 100).toFixed(0)}% over ${micTest.duration_secs.toFixed(1)}s.</p>`
        : `<p style="color:var(--amber)">Frames arrive from <b>${esc(micTest.device)}</b> but only silence (peak ${(micTest.peak * 100).toFixed(1)}%) — unmute the mic and raise its input level in ${soundSettingsLabel}.</p>`;
  const speech = activeSpeech();
  const modelOk = speech.ready;
  const micPermNote = isMac
    ? `<p class="muted">macOS asks for microphone permission the first time DictFlow records.
       Grant it in <b>System Settings → Privacy &amp; Security → Microphone</b> if the dialog didn't appear.</p>`
    : `<p class="muted">Windows guards the mic with one global toggle:
       <b>Settings → Privacy &amp; security → Microphone → Let desktop apps access your microphone</b> must be ON.</p>`;
  const autoPasteNote = isMac
    ? `<p class="muted">Auto-paste uses Cmd+V. Enable Accessibility below so DictFlow can paste into the app you were typing in.</p>`
    : `<p class="muted">No accessibility permission needed on Windows — Ctrl+V injection always works.
       Toggle it in Settings → Auto-paste.</p>`;
  const macPerms = isMac ? `
    <div class="card"><h3>macOS permissions</h3>
      <p class="muted">Same two grants SpeakType uses. Click <b>Enable</b> — allow the macOS prompt, then toggle <b>DictFlow</b> in the Accessibility list (not Terminal). Dev builds from the terminal are wrapped as DictFlow.app so they can appear there.</p>
      ${permRow("microphone", "Microphone", "Capture your voice for dictation.", !!perms?.microphone)}
      ${permRow("accessibility", "Accessibility", "Fn talk key + paste Cmd+V. Look for DictFlow in the app list.", !!perms?.accessibility)}
      ${isMac ? permRow("input_monitoring", "Input Monitoring", "Stops the Globe key from opening the emoji panel while DictFlow is open.", !!perms?.input_monitoring) : ""}
      ${perms?.talk_key_live ? `<p style="color:var(--green);margin:8px 0 0">Talk key is live — hold Fn to dictate.</p>` : perms?.accessibility ? `<p class="muted" style="margin:8px 0 0">Accessibility granted — attaching the talk key…</p>` : ""}
    </div>` : "";
  return `
    <h1>Setup</h1>
    <p class="page-sub">${isMac ? "Enable permissions, then pick a microphone." : "Everything here is a check — no extra permissions needed on Windows."}</p>
    ${macPerms}
    <div class="card"><h3>1 · Microphone</h3>
      ${micPermNote}
      <p class="muted">DictFlow captures from: <b>${esc(status?.audio_device ?? "none found")}</b>
      ${settings?.audio_device ? ` (preferred: ${esc(settings.audio_device)})` : isMac ? " (system default)" : " (Windows default)"}.</p>
      <div class="row" style="margin-bottom:12px">
        <button class="ghost small" id="mic-use-default">${isMac ? "Use system default" : "Use Windows default"}</button>
        <button class="small" id="mic-refresh">Refresh devices</button>
        <button class="small" id="mic-open-settings">Open microphone settings</button>
        <button class="small" id="mic-test" ${micTesting ? "disabled" : ""}>${micTesting ? "Testing… speak now" : `${ico("mic")} Test microphone (1.5s)`}</button>
      </div>
      ${verdict}
      ${devRows}
    </div>
    <div class="card"><h3>2 · Auto-paste</h3>
      ${autoPasteNote}
    </div>
    <div class="card"><h3>3 · Speech model</h3>
      <p>${
        modelOk
          ? `<b>${esc(speech.name)}</b> ready${speech.online ? ` via ${esc(speech.engineLabel)}` : ""}.`
          : "No model ready yet."
      }</p>
      <button class="small ghost" id="setup-models">Open AI Models</button>
    </div>`;
}

export function bind(): void {
  // Permission, microphone-picker and microphone-test controls are shared with
  // Onboarding and bound globally in main.ts.
  (document.getElementById("setup-models") as HTMLButtonElement | null)?.addEventListener("click", () => {
    navigate("models");
  });
}
