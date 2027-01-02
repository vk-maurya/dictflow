import "./style.css";
import { listen } from "@tauri-apps/api/event";
import { attachConsole } from "@tauri-apps/plugin-log";
import logoUrl from "../assets/logo-512.png";
import { mockEnabled, mockState } from "./mockPreview";
import { stopPlayback } from "./lib/actions";
import { activeSpeech } from "./lib/derive";
import { bindGlobal } from "./lib/globalBinds";
import { hooks } from "./lib/hooks";
import { ico } from "./lib/icons";
import {
  applyPerms,
  refreshAudioDevices,
  refreshDict,
  refreshHistory,
  refreshModels,
  refreshPermissions,
  refreshProvider,
  refreshSettings,
  refreshStats,
  refreshStatus,
} from "./lib/loaders";
import { state } from "./lib/store";
import { paintStatusBits } from "./lib/status";
import { startTimer, stopTimer } from "./lib/timers";
import { toast } from "./lib/toast";
import type { DlProgress, NavItem, PermStatus, View } from "./types";
import * as dictateView from "./views/dictate";
import * as dictionaryView from "./views/dictionary";
import * as historyView from "./views/history";
import * as homeView from "./views/home";
import * as modelsView from "./views/models";
import * as onboardView from "./views/onboard";
import * as settingsView from "./views/settings";
import * as setupView from "./views/setup";
import * as statsView from "./views/stats";

const NAV_MAIN: NavItem[] = [
  { id: "home", label: "Dashboard", ico: "home" },
  { id: "dictate", label: "Dictate", ico: "mic" },
  { id: "history", label: "History", ico: "clock" },
  { id: "dictionary", label: "Dictionary", ico: "book" },
  { id: "stats", label: "Insights", ico: "chart" },
  { id: "models", label: "AI Models", ico: "cpu" },
];
const NAV_FOOT: NavItem[] = [
  { id: "setup", label: "Setup", ico: "check" },
  { id: "settings", label: "Settings", ico: "gear" },
];

function navBtn(n: NavItem): string {
  return `<button data-nav="${n.id}" class="${state.view === n.id ? "active" : ""}">${ico(n.ico)}<span>${n.label}</span></button>`;
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

function render(): void {
  if (state.settings && !state.settings.onboarded) {
    state.view = "onboard";
    document.getElementById("app")!.innerHTML = `<main class="main onboard-shell" id="view"></main><div id="toasts"></div>`;
    renderView();
    return;
  }
  document.getElementById("app")!.innerHTML = `
    <aside class="sidebar">
      <div class="brand">
        <div class="brand-mark"><img src="${logoUrl}" alt="DictFlow logo"></div>
        <div class="brand-name">DictFlow</div>
        <span class="brand-pill" id="side-pill">${activeSpeech().online ? "Online" : "Offline"}</span>
      </div>
      <nav class="nav">${NAV_MAIN.map(navBtn).join("")}</nav>
      <nav class="nav nav-foot">${NAV_FOOT.map(navBtn).join("")}</nav>
      <div class="side-footer"><span id="side-dot" class="status-dot dot-gray"></span><span id="side-model">…</span></div>
    </aside>
    <main class="main" id="view"></main>
    <div id="toasts"></div>`;
  document.querySelectorAll("[data-nav]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => {
      stopPlayback();
      state.view = (b as HTMLButtonElement).dataset.nav as View;
      render();
    }
  );
  renderView();
  paintStatusBits();
}

/** The bind() exported by the view module for the active view. */
function currentViewBind(v: View): () => void {
  switch (v) {
    case "onboard": return onboardView.bind;
    case "home": return homeView.bind;
    case "dictate": return dictateView.bind;
    case "models": return modelsView.bind;
    case "setup": return setupView.bind;
    case "history": return historyView.bind;
    case "dictionary": return dictionaryView.bind;
    case "stats": return statsView.bind;
    default: return settingsView.bind;
  }
}

function renderView(): void {
  const box = document.getElementById("view");
  if (!box) return;
  if (state.view === "onboard") box.innerHTML = onboardView.render();
  else if (state.view === "home") box.innerHTML = homeView.render();
  else if (state.view === "dictate") box.innerHTML = dictateView.render();
  else if (state.view === "models") box.innerHTML = modelsView.render();
  else if (state.view === "setup") box.innerHTML = setupView.render();
  else if (state.view === "history") {
    box.innerHTML = historyView.render();
    historyView.renderHistoryList();
  } else if (state.view === "dictionary") box.innerHTML = dictionaryView.render();
  else if (state.view === "stats") box.innerHTML = statsView.render();
  else box.innerHTML = settingsView.render();
  bindGlobal();
  currentViewBind(state.view)();
  paintStatusBits();
}

// Views and actions trigger re-renders through these late-bound hooks.
hooks.render = render;
hooks.renderView = renderView;
hooks.renderHistoryList = () => historyView.renderHistoryList();

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

async function boot(): Promise<void> {
  if (mockEnabled()) {
    const demo = mockState();
    state.status = demo.status;
    state.models = demo.models;
    state.history = demo.history;
    state.usage = demo.usage;
    state.dict = demo.dict;
    state.settings = demo.settings;
    state.provider = demo.provider;
    state.audioDevices = demo.audioDevices;
    state.perms = demo.perms;
    state.lastResult = demo.lastResult;
    if (demo.view) state.view = demo.view as View;
    if (state.view === "stats") state.statsPeriod = "7d";
    render();
    return;
  }
  attachConsole().catch(() => undefined);
  document.addEventListener("contextmenu", (e) => {
    const t = e.target as HTMLElement | null;
    if (t && t.closest("input, textarea, [contenteditable]")) return;
    e.preventDefault();
  });
  render();
  await Promise.all([refreshStatus(), refreshModels(), refreshHistory(), refreshStats(), refreshDict(), refreshSettings(), refreshAudioDevices(), refreshProvider(), refreshPermissions()]);
  render();

  await listen<boolean>("dictflow://recording", (e) => {
    if (e.payload) startTimer();
    else stopTimer();
    refreshStatus();
  });
  await listen<boolean>("dictflow://transcribing", (e) => {
    state.transcribing = e.payload;
    paintStatusBits();
  });
  await listen<boolean>("dictflow://refining", (e) => {
    state.refining = e.payload;
    paintStatusBits();
  });
  await listen<{ message: string; error: boolean }>("dictflow://refine-notice", (e) => {
    toast(e.payload.message, e.payload.error ? "error" : "info");
  });
  await listen<string>("dictflow://download", (e) => toast(e.payload, "info"));
  await listen<DlProgress>("dictflow://download-progress", (e) => {
    const p = e.payload;
    if (p.file === "done") {
      delete state.dlBars[p.model_id];
      refreshModels();
      return;
    }
    const pct = p.total ? Math.round((p.received / p.total) * 100) : null;
    state.dlBars[p.model_id] = { file: p.file, pct };
    const bar = document.getElementById(`dlbar-${p.model_id}`);
    if (bar && pct !== null) bar.style.width = `${pct}%`;
    const lbl = document.getElementById(`dlfile-${p.model_id}`);
    if (lbl) lbl.textContent = `${p.file}${pct !== null ? ` — ${pct}%` : ""}`;
    if ((state.view === "models" || state.view === "onboard") && !bar) renderView();
  });
  await listen("dictflow://history-updated", () => {
    refreshHistory();
    refreshStats();
  });
  await listen<{ peak: number; rms: number }>("dictflow://level", (e) => {
    state.livePeak = e.payload.peak;
    const fill = document.getElementById("level-fill");
    if (fill) fill.style.width = `${Math.round(Math.min(state.livePeak, 1) * 100)}%`;
  });
  await listen<{ text: string; chip_ms?: number }>("dictflow://committed", (e) => {
    state.lastResult = e.payload.text;
    if (state.view === "dictate") renderView();
  });
  await listen<string>("dictflow://cleanup-fallback", (e) => {
    toast(e.payload, "info");
  });
  await listen("dictflow://session-warn", () => {
    toast("19 minutes — still recording. Esc cancels, talk key finishes.", "info");
  });
  await listen<{ from: string; to: string }>("dictflow://device-fallback", (e) => {
    const { from, to } = e.payload;
    toast(from ? `Mic “${from}” gone — using ${to}` : to, "info");
    refreshAudioDevices();
    refreshStatus();
  });

  await listen<PermStatus>("dictflow://permissions", (e) => {
    applyPerms(e.payload);
    if (state.view === "setup" || state.view === "onboard" || state.view === "settings") renderView();
  });

  setInterval(refreshStatus, 2000);
}

boot();
