import { isMac } from "./env";

export const DEFAULT_PROCESS_PROMPT =
  "You are a transcript editor. Clean and lightly rewrite speech-to-text: fix spelling, ASR errors, grammar, and punctuation. Return only the cleaned text.";

export const OPENROUTER_BASE = "https://openrouter.ai/api/v1";

export const AUDIO_HOSTS: { id: string; label: string; base: string; model: string }[] = [
  { id: "openai", label: "OpenAI", base: "https://api.openai.com/v1", model: "whisper-1" },
  { id: "groq", label: "Groq", base: "https://api.groq.com/openai/v1", model: "whisper-large-v3-turbo" },
  { id: "custom", label: "Custom", base: "", model: "" },
];

export function audioHostId(base: string): string {
  const b = (base || "").trim().replace(/\/+$/, "");
  if (b.includes("api.groq.com")) return "groq";
  if (!b || b.includes("api.openai.com")) return "openai";
  return "custom";
}

export function audioHostLabel(base: string): string {
  const id = audioHostId(base);
  if (id === "groq") return "Groq";
  if (id === "openai") return "OpenAI";
  return "Online";
}

export const LANGUAGES: [string, string][] = [
  ["auto", "Auto-detect"],
  ["en", "English"],
  ["de", "German"],
  ["fr", "French"],
  ["es", "Spanish"],
  ["it", "Italian"],
  ["pt", "Portuguese"],
  ["nl", "Dutch"],
  ["hi", "Hindi"],
];

export const CLEANUPS: [string, string][] = [
  ["off", "None — raw transcript"],
  ["light", "Light — fillers only"],
  ["full", "Full — fillers + tidy"],
];

// Platform-native talk keys only. Windows keeps Win / Scroll Lock;
// macOS lists Fn / Cmd / Option, plus F9 and Ctrl+Alt+Space as fallbacks.
export const HOTKEYS: [string, string][] = isMac
  ? [
      ["Fn", "Fn / Globe (recommended)"],
      ["RightCtrl", "Right Ctrl"],
      ["LeftCtrl", "Left Ctrl (cancels on Ctrl+key)"],
      ["FnCtrl", "Fn + Ctrl"],
      ["LeftAlt", "Left Option"],
      ["RightAlt", "Right Option"],
      ["LeftCmd", "Left Cmd"],
      ["RightCmd", "Right Cmd"],
      ["CtrlCmd", "Ctrl + Cmd"],
      ["F9", "F9"],
      ["CtrlAltSpace", "Ctrl + Alt + Space"],
    ]
  : [
      ["RightCtrl", "Right Ctrl (hold)"],
      ["LeftCtrl", "Left Ctrl (cancels on Ctrl+key)"],
      ["LeftAlt", "Left Alt (hold)"],
      ["RightAlt", "Right Alt (hold)"],
      ["LeftWin", "Left Win (hold)"],
      ["RightWin", "Right Win (hold)"],
      ["CtrlWin", "Ctrl + Win (hold both)"],
      ["ScrollLock", "Scroll Lock"],
      ["F9", "F9"],
      ["CtrlAltSpace", "Ctrl + Alt + Space"],
    ];

export const UTILITY_KEYS: [string, string][] = isMac
  ? [
      ["Shift+Alt+Z", "Shift + Option + Z"],
      ["Shift+Alt+X", "Shift + Option + X"],
      ["Ctrl+Alt+Z", "Ctrl + Option + Z"],
      ["Ctrl+Alt+X", "Ctrl + Option + X"],
      ["Ctrl+Shift+Z", "Ctrl + Shift + Z"],
      ["Ctrl+Shift+X", "Ctrl + Shift + X"],
    ]
  : [
      ["Shift+Alt+Z", "Shift + Alt + Z"],
      ["Shift+Alt+X", "Shift + Alt + X"],
      ["Ctrl+Alt+Z", "Ctrl + Alt + Z"],
      ["Ctrl+Alt+X", "Ctrl + Alt + X"],
      ["Ctrl+Shift+Z", "Ctrl + Shift + Z"],
      ["Ctrl+Shift+X", "Ctrl + Shift + X"],
    ];

export const REFINE_KEYS: [string, string][] = isMac
  ? [
      ["Off", "Off"],
      ["Alt+1", "Option + 1"],
      ["Shift+Alt+1", "Shift + Option + 1"],
      ["Ctrl+Alt+1", "Ctrl + Option + 1"],
    ]
  : [
      ["Off", "Off"],
      ["Alt+1", "Alt + 1"],
      ["Shift+Alt+1", "Shift + Alt + 1"],
      ["Ctrl+Alt+1", "Ctrl + Alt + 1"],
    ];

export const OVERLAY_EDGES: [string, string][] = [
  ["top", "Top"],
  ["bottom", "Bottom"],
  ["left", "Left"],
  ["right", "Right"],
];

export const MODE_OPTIONS: [string, string][] = isMac
  ? [["hold", "Hold key to talk, release to stop"], ["toggle", "Tap to start, tap to stop"], ["double_tap", "Double-tap to start, tap to stop"]]
  : [["hold", "Hold to talk"], ["toggle", "Toggle"]];

/** `<option>` tags for a value/label list, marking the saved value. */
export function optionTags(pairs: [string, string][], current: string | undefined): string {
  return pairs
    .map(([v, l]) => `<option value="${v}" ${current === v ? "selected" : ""}>${l}</option>`)
    .join("");
}

/** A preset option list plus the saved value if it is not already listed. */
export function withCurrentOption(
  preset: [string, string][],
  current: string | undefined,
  label: (value: string) => string,
): [string, string][] {
  const list: [string, string][] = preset.map(([v, l]) => [v, l]);
  if (current && !list.some(([v]) => v === current)) {
    list.push([current, label(current)]);
  }
  return list;
}

export function refineKeyLabel(key: string | undefined): string {
  if (!key || key === "Off") return "Off";
  return isMac ? key.replaceAll("Alt", "Option") : key;
}

export function refineKeyOptions(current: string | undefined): [string, string][] {
  return withCurrentOption(REFINE_KEYS, current, refineKeyLabel);
}

export function talkKeyLabel(k: string): string {
  switch (k) {
    case "Fn": return "Fn";
    case "FnCtrl": return "Fn + Ctrl";
    case "RightCtrl": return "Right Ctrl";
    case "LeftCtrl": return "Left Ctrl";
    case "LeftAlt": return isMac ? "Left Option" : "Left Alt";
    case "RightAlt": return isMac ? "Right Option" : "Right Alt";
    case "LeftWin":
    case "LeftCmd": return isMac ? "Left Cmd" : "Left Win";
    case "RightWin":
    case "RightCmd": return isMac ? "Right Cmd" : "Right Win";
    case "CtrlWin":
    case "CtrlCmd": return isMac ? "Ctrl + Cmd" : "Ctrl + Win";
    case "ScrollLock": return "Scroll Lock";
    case "F9": return "F9";
    default: return "Ctrl + Alt + Space";
  }
}

export function hotkeySelectOptions(current: string | undefined): [string, string][] {
  return withCurrentOption(HOTKEYS, current, talkKeyLabel);
}

