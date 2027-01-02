import { open } from "@tauri-apps/plugin-dialog";
import { ico } from "./icons";
import { api } from "./ipc";
import { refreshAudioDevices, refreshHistory, refreshModels, refreshSettings, refreshStatus } from "./loaders";
import { rerender, rerenderView } from "./hooks";
import { state } from "./store";
import { toast } from "./toast";

export async function toggleRecord(): Promise<void> {
  const msg = await api.toggleRecording();
  if (msg !== null) {
    state.lastResult = msg;
    await refreshStatus();
    await refreshHistory();
    if (state.view === "dictate") rerenderView();
  }
}

export async function downloadModel(id: string): Promise<void> {
  state.dlBars[id] = { file: "starting…", pct: null };
  if (state.view === "models") rerenderView();
  const msg = await api.downloadModel(id);
  delete state.dlBars[id];
  if (msg !== null) toast(msg, "success");
  await refreshModels();
  await refreshStatus();
  // If you have no working model yet (e.g. you just downloaded the selected
  // one), switch to it so Dictate lights up immediately.
  if (msg !== null && state.status && !state.status.model_loaded) {
    await selectModel(id);
  }
}

export async function selectModel(id: string): Promise<void> {
  const msg = await api.selectModel(id);
  if (msg !== null) toast(msg, "success");
  await refreshModels();
  await refreshStatus();
  await refreshSettings();
  if (state.view !== "models" && state.view !== "onboard") rerenderView();
}

export async function copyText(t: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(t);
    toast("Copied to clipboard", "success");
  } catch {
    toast("Copy failed", "error");
  }
}

export function stopPlayback(): void {
  state.playingAudio?.pause();
  if (state.playingAudio) URL.revokeObjectURL(state.playingAudio.src);
  state.playingAudio = null;
  state.playingName = null;
}

export function refreshPlayLabels(): void {
  document.querySelectorAll("[data-play]").forEach((b) => {
    const p = (b as HTMLButtonElement).dataset.play!;
    const n = p.split(/[\\/]/).pop() ?? p;
    (b as HTMLButtonElement).innerHTML = state.playingName === n ? `${ico("pause")} Playing` : `${ico("play")} Play`;
  });
}

export async function togglePlay(audioPath: string): Promise<void> {
  const name = audioPath.split(/[\\/]/).pop() ?? audioPath;
  if (state.playingAudio && state.playingName === name) {
    stopPlayback();
    refreshPlayLabels();
    return;
  }
  stopPlayback();
  const bytes = await api.readAudioFile(name);
  if (!bytes) return;
  const url = URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: "audio/wav" }));
  const el = new Audio(url);
  state.playingAudio = el;
  state.playingName = name;
  el.onended = () => {
    stopPlayback();
    refreshPlayLabels();
  };
  try {
    await el.play();
  } catch {
    toast("Playback failed", "error");
    stopPlayback();
  }
  refreshPlayLabels();
}

export async function transcribeFile(): Promise<void> {
  const path = await open({
    multiple: false,
    filters: [{ name: "WAV audio", extensions: ["wav"] }],
  }).catch(() => null);
  if (typeof path !== "string" || !path) return;
  state.lastResult = "Transcribing file…";
  if (state.view === "dictate") rerenderView();
  const text = await api.transcribeFile(path);
  if (text !== null) {
    state.lastResult = text;
    toast("File transcribed — saved to History", "success");
    await refreshHistory();
  } else {
    state.lastResult = null;
  }
  if (state.view === "dictate") rerenderView();
}

export async function finishOnboarding(): Promise<void> {
  if (!state.settings) return;
  const res = await api.setSettings({ ...state.settings, onboarded: true });
  if (res) {
    state.settings = res;
    state.view = "home";
    rerender();
  }
}

export async function pickAudioDevice(name: string | null): Promise<void> {
  if (!state.settings) return;
  const res = await api.setSettings({ ...state.settings, audio_device: name });
  if (res) {
    state.settings = res;
    await refreshAudioDevices();
    await refreshStatus();
  }
}
