import { activeSpeech, talkKey } from "../lib/derive";
import { isMac } from "../lib/env";
import {
  calcWpm,
  dayHeading,
  esc,
  fmtClockTime,
  fmtCompact,
  greeting,
  periodTotals,
  streakInfo,
} from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { ico } from "../lib/icons";
import { state } from "../lib/store";
import type { HistoryItem } from "../types";

export function render(): string {
  const history = state.history;
  const all = periodTotals(state.usage, "all");
  const { current } = streakInfo(state.usage);
  const wpm = calcWpm(all.words, all.audio_secs);
  const q = state.homeQuery.trim().toLowerCase();
  const items = (q ? history.filter((h) => h.text.toLowerCase().includes(q)) : history).slice(0, 60);
  const speech = activeSpeech();
  const ready = speech.ready;
  const groups: { head: string; items: { h: HistoryItem; idx: number }[] }[] = [];
  for (const h of items) {
    const head = dayHeading(h.date_unix);
    const last = groups[groups.length - 1];
    if (!last || last.head !== head) groups.push({ head, items: [] });
    groups[groups.length - 1].items.push({ h, idx: history.indexOf(h) });
  }
  const search = `<div class="timeline-search">${ico("search")}<input type="text" id="home-q" placeholder="Search" value="${esc(state.homeQuery)}"></div>`;
  const feed = groups.length
    ? groups
        .map(
          (g, gi) => `<div class="timeline-head"><span>${g.head}</span>${gi === 0 ? search : ""}</div>${g.items
            .map(
              ({ h, idx }) => `<div class="tl-row">
            <div class="tl-time">${fmtClockTime(h.date_unix)}</div>
            <div class="tl-text">${esc(h.text)}</div>
            <div class="tl-actions"><button class="icon-only" data-copy-hist="${idx}" title="Copy">${ico("copy")}</button></div>
          </div>`
            )
            .join("")}`
        )
        .join("")
    : `<div class="timeline-head"><span>TODAY</span>${search}</div>
       <div class="empty">${q ? "No matches." : `Nothing yet — hold ${esc(talkKey())} and speak.`}</div>`;
  return `
    <div class="home">
      <div class="home-feed">
        <div class="greeting">${greeting()}</div>
        <div class="hero-banner">
          <h2>${ready ? `Dictate anywhere on ${isMac ? "macOS" : "Windows"}` : "Set up DictFlow in a minute"}</h2>
          <p>${
            ready
              ? speech.online
                ? `Hold ${esc(talkKey())} and speak. Audio is transcribed by <b>${esc(speech.name)}</b> via ${esc(speech.engineLabel)}.`
                : `Hold ${esc(talkKey())} and speak. Text lands in the focused app. Everything stays on this PC.`
              : "Download a speech model first. After that, dictation is fully offline."
          }</p>
          <div><button class="light" id="${ready ? "hero-dictate" : "goto-models"}">${ready ? "Start now" : "Open AI Models"}</button></div>
        </div>
        ${feed}
      </div>
      <aside class="home-rail">
        <div class="rail-stat"><div class="n">${fmtCompact(all.words)}</div><div class="c">total words</div></div>
        <div class="rail-stat"><div class="n">${wpm || "—"}</div><div class="c">wpm</div></div>
        <div class="rail-stat"><div class="n">${current || 0}</div><div class="c">day streak</div></div>
        <div class="rail-card">
          <h4>${ready ? esc(speech.name) : "No model yet"}</h4>
          <p>${
            ready
              ? speech.online
                ? `Hold the talk key in any app. Speech uses ${esc(speech.engineLabel)} (${esc(speech.name)}).`
                : "Hold the talk key in any app. Text never leaves this PC."
              : "Download a model from AI Models to start dictating offline."
          }</p>
          <button class="accent small" id="goto-history">View history</button>
        </div>
      </aside>
    </div>`;
}

export function bind(): void {
  // `#goto-models`, `#goto-history`, `#hero-dictate` and `[data-copy-hist]`
  // also appear in other views (or replace the shell) and are bound in
  // lib/globalBinds.ts. This view only owns its search box.
  const hq = document.getElementById("home-q") as HTMLInputElement | null;
  hq?.addEventListener("input", () => {
    state.homeQuery = hq.value;
    const pos = hq.selectionStart;
    rerenderView();
    const next = document.getElementById("home-q") as HTMLInputElement | null;
    if (next) {
      next.focus();
      const caret = pos ?? state.homeQuery.length;
      next.setSelectionRange(caret, caret);
    }
  });
}
