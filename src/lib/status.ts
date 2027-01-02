import { activeSpeech, talkHold, talkKey } from "./derive";
import { state } from "./store";
import { startTimer, stopTimer } from "./timers";

/** Lightweight tick: update footer + dictate bits without clobbering forms. */
export function paintStatusBits(): void {
  const status = state.status;
  if (!status) return;
  const dot = document.getElementById("side-dot");
  if (dot) {
    dot.className =
      "status-dot " +
      (status.recording ? "dot-red" : state.transcribing ? "dot-amber" : activeSpeech().ready ? "dot-green" : "dot-gray");
  }
  const ft = document.getElementById("side-model");
  if (ft) {
    const speech = activeSpeech();
    ft.textContent = `${speech.engineLabel} • ${speech.name}`;
  }
  const pill = document.getElementById("side-pill");
  if (pill) pill.textContent = activeSpeech().online ? "Online" : "Offline";
  const ms = document.getElementById("mic-state");
  if (ms) {
    const key = talkKey();
    ms.textContent = status.recording
      ? `Recording — ${talkHold() ? `release ${key}` : `press ${key} again`} to finish`
      : state.refining
        ? "Refining selection"
        : state.transcribing
          ? "Transcribing"
          : `Idle — ${talkHold() ? `hold ${key}` : `press ${key}`} to talk`;
  }
  const mb = document.getElementById("mic-btn") as HTMLButtonElement | null;
  if (mb) mb.classList.toggle("recording", status.recording);
  if (status.recording) startTimer();
  else stopTimer();
}
