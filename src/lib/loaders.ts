import { isMac } from "./env";
import { hooks } from "./hooks";
import { api } from "./ipc";
import { derivePhase } from "./phase";
import { state } from "./store";
import { paintStatusBits } from "./status";
import { toast } from "./toast";
import type { PermStatus } from "../types";

export async function refreshStatus(): Promise<void> {
  const s = await api.getStatus();
  if (s) {
    state.status = s;
    // Derive transcribing/refining from the status snapshot so a missed
    // event (reload, race) can never leave the dashboard stale.
    const phase = derivePhase(s);
    state.transcribing = phase === "transcribing";
    if (typeof s.refining === "boolean") state.refining = s.refining;
    paintStatusBits();
  }
}

export async function refreshModels(): Promise<void> {
  const [m, t] = await Promise.all([api.getModels(), api.getTextModel()]);
  if (m) {
    state.models = m;
  }
  if (t) state.textModel = t;
  if ((m || t) && (state.view === "models" || state.view === "onboard")) hooks.renderView();
  if (m || t) paintStatusBits();
}

export async function refreshHistory(): Promise<void> {
  const h = await api.getHistory();
  if (h) {
    state.history = h;
    if (state.view === "history") hooks.renderHistoryList();
    if (state.view === "stats" || state.view === "home" || state.view === "dictate") hooks.renderView();
  }
}

export async function refreshStats(): Promise<void> {
  const s = await api.getStats();
  if (s) {
    state.usage = s;
    if (state.view === "stats" || state.view === "home") hooks.renderView();
  }
}

export async function refreshDict(): Promise<void> {
  const d = await api.getDictionary();
  if (d) {
    state.dict = d;
    if (state.view === "dictionary") hooks.renderView();
  }
}

export async function refreshSettings(): Promise<void> {
  const s = await api.getSettings();
  if (s) {
    state.settings = s;
    if (state.view === "settings") hooks.renderView();
    paintStatusBits();
  }
}

export async function refreshProvider(): Promise<void> {
  const p = await api.getProviderStatus();
  if (p) state.provider = p;
}

export async function refreshAudioDevices(): Promise<void> {
  const d = await api.getAudioDevices();
  if (d) {
    state.audioDevices = d;
    if (state.view === "setup" || state.view === "onboard" || state.view === "settings") hooks.renderView();
  }
}

export async function refreshPermissions(): Promise<void> {
  if (!isMac) {
    state.perms = { microphone: true, accessibility: true, input_monitoring: true, talk_key_live: true };
    return;
  }
  const p = await api.getPermissions();
  if (p) applyPerms(p);
}

export function applyPerms(p: PermStatus): void {
  const becameLive = p.talk_key_live && !state.talkKeyWasLive;
  state.perms = p;
  state.talkKeyWasLive = p.talk_key_live;
  if (becameLive) toast("Talk key is live — hold Fn (or your chosen key) to dictate", "success");
}
