// Types (mirror src-tauri)

export type Engine = "whisper" | "parakeet";
export type View = "home" | "dictate" | "models" | "setup" | "history" | "dictionary" | "stats" | "settings" | "onboard";
export type OnboardStep = "welcome" | "permissions" | "talkkey" | "mictest" | "download";
export type StatsPeriod = "today" | "7d" | "30d" | "all";
export type Phase = "idle" | "recording" | "transcribing" | "refining";

export interface DayBucket {
  dictations: number;
  words: number;
  audio_secs: number;
  raw_words: number;
  dict_hits: number;
}
export interface UsageStats {
  lifetime_dictations: number;
  lifetime_words: number;
  lifetime_audio_secs: number;
  lifetime_raw_words: number;
  lifetime_dict_hits: number;
  by_day: Record<string, DayBucket>;
}

export interface ModelFile {
  name: string;
  url: string;
  expected_bytes: number;
}
export interface ModelStatus {
  id: string;
  name: string;
  engine: Engine;
  languages: string;
  size_label: string;
  speed: number;
  accuracy: number;
  essence: string;
  min_ram_gb: number;
  files: ModelFile[];
  downloaded: boolean;
  active: boolean;
  downloading: boolean;
}
export interface TextModelStatus {
  id: string;
  name: string;
  size_label: string;
  languages: string;
  downloaded: boolean;
  runtime_ready: boolean;
  downloading: boolean;
  active: boolean;
  attribution: string;
}
export interface HistoryItem {
  text: string;
  date_unix: number;
  duration_secs: number;
  model: string;
  audio_path: string | null;
  raw_text?: string;
  words_out?: number;
  dict_hits?: number;
  cleanup?: string;
}
export interface DictionaryEntry {
  id: string;
  trigger: string;
  replacement: string;
  enabled: boolean;
  whole_word: boolean;
  kind?: string;
  starred?: boolean;
  usage?: number;
}
export interface Settings {
  model_id: string;
  language: string;
  auto_paste: boolean;
  cleanup: string;
  translate: boolean;
  hotkey_key: string;
  recording_mode: string;
  audio_device: string | null;
  overlay_enabled: boolean;
  overlay_edge: string;
  overlay_offset: number;
  overlay_free: boolean;
  overlay_x: number;
  overlay_y: number;
  overlay_screen_w?: number;
  overlay_screen_h?: number;
  paste_last_key: string;
  copy_last_key: string;
  refine_selection_key: string;
  onboarded: boolean;
  session_cap: boolean;
  segment_dictation: boolean;
  audio_backend: string;
  audio_api_base: string;
  audio_api_model: string;
  llm_backend: string;
  llm_api_base: string;
  llm_api_model: string;
  llm_temperature: number;
  llm_timeout_ms: number;
  llm_preset: string;
  llm_custom_prompt: string;
  llm_enabled: boolean;
  s1_styling?: string;
  s1_structure?: string;
  s1_context?: string;
}
export interface ProviderStatus {
  audio_key_masked: string;
  llm_key_masked: string;
  has_audio_key: boolean;
  has_llm_key: boolean;
  default_prompt: string;
  prompt_presets: Record<string, string>;
}
export interface Status {
  recording: boolean;
  model_id: string;
  engine: Engine;
  engine_label: string;
  model_loaded: boolean;
  whisper_binary: string | null;
  data_dir: string;
  audio_device: string | null;
  version: string;
  recommended_model: string;
  transcribing: boolean;
  refining?: boolean;
  speech_source?: string;
  speech_model?: string;
  speech_model_name?: string;
  speech_ready?: boolean;
}
export interface DlProgress {
  model_id: string;
  file: string;
  received: number;
  total: number | null;
}
export interface UpdateInfo {
  current: string;
  latest: string | null;
  url: string | null;
  available: boolean;
  configured: boolean;
}
export interface AudioDeviceInfo {
  name: string;
  sample_rate: number;
  channels: number;
  is_default: boolean;
  is_selected: boolean;
}
export interface MicTest {
  duration_secs: number;
  peak: number;
  samples: number;
  device: string;
  sample_rate: number;
  channels: number;
  callbacks: boolean;
}
export interface PermStatus {
  microphone: boolean;
  accessibility: boolean;
  input_monitoring: boolean;
  talk_key_live: boolean;
}
export type NavItem = { id: View; label: string; ico: string };

export interface AppStatus {
  recording: boolean;
  transcribing: boolean;
  refining?: boolean;
}

export interface LevelPayload {
  peak: number;
  rms?: number;
  bins?: number[];
  elapsed?: number;
}
