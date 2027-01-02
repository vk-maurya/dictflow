import { isMac } from "./env";
import { audioHostLabel, DEFAULT_PROCESS_PROMPT, talkKeyLabel } from "./options";
import { state } from "./store";
import type { HistoryItem } from "../types";

/** Live speech source: local catalog name, or the online API model name. */
export function activeSpeech(): {
  id: string;
  name: string;
  engineLabel: string;
  languages: string;
  ready: boolean;
  online: boolean;
} {
  const { settings, models, status } = state;
  const online = settings?.audio_backend === "openai_compat";
  if (online) {
    const name = (settings?.audio_api_model ?? "").trim() || "online model";
    return {
      id: name,
      name,
      engineLabel: audioHostLabel(settings?.audio_api_base ?? ""),
      languages: "via API",
      ready: Boolean((settings?.audio_api_model ?? "").trim()),
      online: true,
    };
  }
  const m = models.find((x) => x.id === status?.model_id);
  return {
    id: status?.model_id ?? "",
    name: m?.name ?? status?.speech_model_name ?? status?.model_id ?? "No model",
    engineLabel: status?.engine_label ?? "Local",
    languages: m?.languages ?? "",
    ready: Boolean(status?.model_loaded),
    online: false,
  };
}

export function historyModelLabel(id: string): { name: string; engine: string } {
  if (!id) return { name: "", engine: "" };
  const m = state.models.find((x) => x.id === id);
  if (m) return { name: m.name, engine: m.engine };
  return { name: id, engine: "api" };
}

export function processPromptFor(preset: string, custom: string): string {
  if (preset === "custom" && custom.trim()) return custom;
  return state.provider?.prompt_presets?.[preset] || state.provider?.default_prompt || DEFAULT_PROCESS_PROMPT;
}

export function resolveSavedPrompt(preset: string, text: string): { preset: string; custom: string } {
  const trimmed = text.trim();
  const defaults = state.provider?.prompt_presets ?? {};
  if (preset !== "custom" && (!trimmed || trimmed === (defaults[preset] ?? "").trim())) {
    return { preset, custom: "" };
  }
  if (trimmed === (defaults.clean ?? DEFAULT_PROCESS_PROMPT).trim()) {
    return { preset: "clean", custom: "" };
  }
  for (const [id, body] of Object.entries(defaults)) {
    if (trimmed === body.trim()) return { preset: id, custom: "" };
  }
  return { preset: "custom", custom: trimmed };
}

/** Display name of the configured talk key. */
export function talkKey(): string {
  const k = state.settings?.hotkey_key ?? (isMac ? "Fn" : "RightCtrl");
  const mode = state.settings?.recording_mode ?? "hold";
  const label = talkKeyLabel(k);
  if (mode === "double_tap") return `double-tap ${label}`;
  return label;
}

/** True when the talk key is a hold-to-talk single key. */
export function talkHold(): boolean {
  const mode = state.settings?.recording_mode ?? "hold";
  return (
    mode === "hold" &&
    (state.settings?.hotkey_key ?? (isMac ? "Fn" : "RightCtrl")) !== "CtrlAltSpace"
  );
}

export function historyFiltered(): HistoryItem[] {
  const q = state.historyQuery.trim().toLowerCase();
  if (!q) return state.history;
  return state.history.filter((h) => h.text.toLowerCase().includes(q));
}
