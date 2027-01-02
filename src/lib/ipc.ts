import { invoke } from "@tauri-apps/api/core";
import { error as logError } from "@tauri-apps/plugin-log";
import { mockEnabled } from "../mockPreview";
import { toast } from "./toast";
import type {
  AudioDeviceInfo,
  DictionaryEntry,
  HistoryItem,
  MicTest,
  ModelStatus,
  PermStatus,
  ProviderStatus,
  Settings,
  Status,
  TextModelStatus,
  UpdateInfo,
  UsageStats,
} from "../types";

/**
 * Tauri v2 arg convention: Rust command params are snake_case; the JS side
 * passes camelCase keys (e.g. `audioApiKey`, `wholeWord`). Each wrapper below
 * is the single place a command name and its arg keys live.
 */

/** Raw typed wrappers — throwing, no UI side effects. Used by the overlay. */
export const ipc = {
  getStatus: () => invoke<Status>("get_status"),
  getSettings: () => invoke<Settings>("get_settings"),
  toggleRecording: () => invoke<string>("toggle_recording"),
  setOverlayHitRect: (x: number, y: number, w: number, h: number) =>
    invoke<void>("set_overlay_hit_rect", { x, y, w, h }),
  setOverlayDrag: (active: boolean) => invoke<void>("set_overlay_drag", { active }),
  beginOverlayMove: () => invoke<void>("begin_overlay_move"),
  moveOverlayBy: (dx: number, dy: number) => invoke<void>("move_overlay_by", { dx, dy }),
  endOverlayMove: (moved: boolean) => invoke<void>("end_overlay_move", { moved }),
} as const;

/** Generic safe invoke: mock short-circuit + error toast + log, returns null on failure. */
export async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T | null> {
  if (mockEnabled()) return null;
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    logError(`invoke ${cmd} failed: ${e}`);
    toast(`${e}`, "error");
    return null;
  }
}

/** One typed wrapper per command invoked by the main window. */
export const api = {
  // status / models
  getStatus: () => call<Status>("get_status"),
  getModels: () => call<ModelStatus[]>("get_models"),
  getTextModel: () => call<TextModelStatus>("get_text_model"),
  selectModel: (id: string) => call<string>("select_model", { id }),
  downloadModel: (id: string) => call<string>("download_model", { id }),
  cancelDownload: (id: string) => call<string>("cancel_download", { id }),
  deleteModel: (id: string) => call<string>("delete_model", { id }),
  downloadTextModel: () => call<string>("download_text_model"),
  deleteTextModel: () => call<string>("delete_text_model"),

  // history / audio
  getHistory: () => call<HistoryItem[]>("get_history"),
  getStats: () => call<UsageStats>("get_stats"),
  deleteHistoryItem: (index: number) => call<void>("delete_history_item", { index }),
  clearHistory: () => call<void>("clear_history"),
  readAudioFile: (name: string) => call<number[]>("read_audio_file", { name }),
  transcribeFile: (path: string) => call<string>("transcribe_file", { path }),

  // dictionary
  getDictionary: () => call<DictionaryEntry[]>("get_dictionary"),
  addDictionaryEntry: (trigger: string, replacement: string, wholeWord: boolean, kind: string) =>
    call<DictionaryEntry[]>("add_dictionary_entry", { trigger, replacement, wholeWord, kind }),
  setDictionaryEnabled: (id: string, enabled: boolean) =>
    call<void>("set_dictionary_enabled", { id, enabled }),
  deleteDictionaryEntry: (id: string) => call<void>("delete_dictionary_entry", { id }),
  starDictionaryEntry: (id: string, starred: boolean) =>
    call<DictionaryEntry[]>("star_dictionary_entry", { id, starred }),
  addCorrection: (heard: string, written: string) =>
    call<DictionaryEntry[]>("add_correction", { heard, written }),
  addSymbolPresets: () => call<DictionaryEntry[]>("add_symbol_presets"),
  exportDictionary: (path: string) => call<string>("export_dictionary", { path }),
  importDictionary: (path: string) => call<DictionaryEntry[]>("import_dictionary", { path }),

  // settings / provider
  getSettings: () => call<Settings>("get_settings"),
  setSettings: (settings: Settings) => call<Settings>("set_settings", { settings }),
  getProviderStatus: () => call<ProviderStatus>("get_provider_status"),
  setProviderSecrets: (audioApiKey: string | null, llmApiKey: string | null) =>
    call<ProviderStatus>("set_provider_secrets", { audioApiKey, llmApiKey }),
  testLlm: () => call<string>("test_llm"),
  testAudioApi: () => call<string>("test_audio_api"),

  // dictation / devices / permissions / system
  toggleRecording: () => call<string>("toggle_recording"),
  cancelDictation: () => call<string>("cancel_dictation"),
  getAudioDevices: () => call<AudioDeviceInfo[]>("get_audio_devices"),
  testMicrophone: () => call<MicTest>("test_microphone"),
  getPermissions: () => call<PermStatus>("get_permissions"),
  requestPermission: (kind: string) => call<PermStatus>("request_permission", { kind }),
  openMicSettings: () => call<void>("open_mic_settings"),
  onboardStep: (current: string, backward: boolean) =>
    call<string>("onboard_step", { current, backward }),
  checkForUpdates: () => call<UpdateInfo>("check_for_updates"),
} as const;
