import { copyText, toggleRecord, transcribeFile } from "../lib/actions";
import { activeSpeech, talkHold, talkKey } from "../lib/derive";
import { esc } from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { ico } from "../lib/icons";
import { api } from "../lib/ipc";
import { refreshStatus } from "../lib/loaders";
import { refineKeyLabel } from "../lib/options";
import { state } from "../lib/store";
import { toast } from "../lib/toast";

export function render(): string {
  const { status, settings, lastResult } = state;
  const speech = activeSpeech();
  const last = lastResult
    ? `<div class="card"><h3>Last result</h3><div class="result-box">${esc(lastResult)}</div>
       <div class="row" style="margin-top:10px"><button class="ghost small" id="copy-last">Copy</button></div></div>`
    : "";
  const warn =
    !speech.ready
      ? `<div class="card warn-card"><h3>No model ready</h3>
         <p class="muted">${
           speech.online
             ? `Set an API model name on AI Models — speech is currently using the online source.`
             : `Download <b>${esc(speech.name)}</b> from AI Models first — everything runs offline after that.`
         }</p>
         <button class="small" id="goto-models">Open AI Models</button></div>`
      : "";
  const whisperWarn =
    !speech.online && status && status.engine === "whisper" && status.model_loaded && !status.whisper_binary
      ? `<div class="card warn-card"><h3>Whisper engine needs its binary</h3>
         <p class="muted">Place <code>whisper-cli.exe</code> (whisper.cpp build) in <code>${esc(status.data_dir)}\\bin</code> or on PATH. Parakeet models need no binary.</p></div>`
      : "";
  const using = speech.name
    ? speech.online
      ? ` • Using <b>${esc(speech.name)}</b> (${esc(speech.engineLabel)})`
      : ` • Using <b>${esc(speech.name)}</b>${speech.languages ? ` (${esc(speech.languages)})` : ""}`
    : "";
  return `
    <h1>Dictate</h1>
    <p class="page-sub">${
      speech.online
        ? `Press the mic, speak, press again — text lands in the focused app. Speech uses <b>${esc(speech.name)}</b> via ${esc(speech.engineLabel)}.`
        : "Press the mic, speak, press again — text lands in whatever app has focus. 100% offline."
    }</p>
    ${warn}${whisperWarn}
    <div class="card">
      <div class="mic-wrap">
        <button class="mic-btn${status?.recording ? " recording" : ""}" id="mic-btn">${ico("mic")}</button>
        <div class="mic-state" id="mic-state"></div>
        <div class="rec-timer" id="rec-timer" hidden></div>
      </div>
      <p class="hotkey-hint muted">Talk key <code>${talkHold() ? `hold ${talkKey()}` : talkKey()}</code> works from any app
      ${using}
      • Esc cancels this take
      • Paste last <code>${esc(settings?.paste_last_key ?? "Shift+Alt+Z")}</code>
      • Copy last <code>${esc(settings?.copy_last_key ?? "Shift+Alt+X")}</code>
      • Refine selection <code>${esc(refineKeyLabel(settings?.refine_selection_key))}</code></p>
      <div class="level-meter" id="level-meter" ${status?.recording ? "" : "hidden"}><div id="level-fill" style="width:${Math.round(Math.min(state.livePeak, 1) * 100)}%"></div></div>
      ${status?.recording ? `<div class="row" style="justify-content:center;margin-top:12px"><button class="danger-ghost small" id="cancel-rec">Cancel (Esc)</button></div>` : ""}
      <div class="row" style="justify-content:center;margin-top:12px">
        <button class="ghost small" id="file-btn">${ico("file")} Transcribe audio file (WAV)</button>
      </div>
    </div>
    ${last}`;
}

export function bind(): void {
  (document.getElementById("mic-btn") as HTMLButtonElement | null)?.addEventListener("click", toggleRecord);
  (document.getElementById("cancel-rec") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const msg = await api.cancelDictation();
    if (msg !== null) {
      toast("Take discarded", "info");
      await refreshStatus();
      if (state.view === "dictate") rerenderView();
    }
  });
  (document.getElementById("copy-last") as HTMLButtonElement | null)?.addEventListener("click", () => {
    if (state.lastResult) copyText(state.lastResult);
  });
  // `#goto-models` also appears in Home (not-ready hero) and is bound globally.
  (document.getElementById("file-btn") as HTMLButtonElement | null)?.addEventListener("click", transcribeFile);
}
