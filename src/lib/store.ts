import type {
  AudioDeviceInfo,
  DictionaryEntry,
  Engine,
  HistoryItem,
  MicTest,
  ModelStatus,
  OnboardStep,
  PermStatus,
  ProviderStatus,
  Settings,
  StatsPeriod,
  Status,
  TextModelStatus,
  UsageStats,
  View,
} from "../types";

/**
 * Module-level dashboard state. Views read it directly; loaders and actions
 * write it. Kept in one typed object instead of 29 loose `let` bindings so a
 * field rename is a compile error everywhere.
 */
export interface AppState {
  view: View;
  status: Status | null;
  models: ModelStatus[];
  textModel: TextModelStatus | null;
  history: HistoryItem[];
  usage: UsageStats | null;
  dict: DictionaryEntry[];
  settings: Settings | null;
  statsPeriod: StatsPeriod;
  recordStartedAt: number | null;
  recordTick: number | null;
  transcribing: boolean;
  refining: boolean;
  lastResult: string | null;
  modelFilter: "all" | Engine;
  historyQuery: string;
  homeQuery: string;
  dlBars: Record<string, { file: string; pct: number | null }>;
  audioDevices: AudioDeviceInfo[] | null;
  micTest: MicTest | null;
  micTesting: boolean;
  onboardStep: OnboardStep;
  livePeak: number;
  perms: PermStatus | null;
  talkKeyWasLive: boolean;
  dictTab: "vocab" | "snippet";
  correctingIdx: number | null;
  modelsPane: "audio" | "llm";
  provider: ProviderStatus | null;
  playingAudio: HTMLAudioElement | null;
  playingName: string | null;
}

export const state: AppState = {
  view: "home",
  status: null,
  models: [],
  textModel: null,
  history: [],
  usage: null,
  dict: [],
  settings: null,
  statsPeriod: "today",
  recordStartedAt: null,
  recordTick: null,
  transcribing: false,
  refining: false,
  lastResult: null,
  modelFilter: "all",
  historyQuery: "",
  homeQuery: "",
  dlBars: {},
  audioDevices: null,
  micTest: null,
  micTesting: false,
  onboardStep: "welcome",
  livePeak: 0,
  perms: null,
  talkKeyWasLive: false,
  dictTab: "vocab",
  correctingIdx: null,
  modelsPane: "audio",
  provider: null,
  playingAudio: null,
  playingName: null,
};
