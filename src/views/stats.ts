import { historyModelLabel } from "../lib/derive";
import {
  calcWpm,
  dayKeys,
  esc,
  fmtConsumed,
  fmtTimeSaved,
  heatLevel,
  noon,
  periodTotals,
  shiftDays,
  streakInfo,
  ymd,
} from "../lib/format";
import { rerenderView } from "../lib/hooks";
import { state } from "../lib/store";
import type { DayBucket, StatsPeriod } from "../types";

function heroTiles(t: DayBucket): string {
  const cleaned = Math.max(0, t.raw_words - t.words);
  const extra =
    t.dict_hits > 0 || cleaned > 0
      ? `<div class="stat"><div class="num">${t.dict_hits.toLocaleString()}</div><div class="cap">Dictionary hits</div></div>
         ${cleaned > 0 ? `<div class="stat"><div class="num">${cleaned.toLocaleString()}</div><div class="cap">Words cleaned</div></div>` : ""}`
      : "";
  return `
    <div class="stat-grid">
      <div class="stat"><div class="num">${fmtConsumed(t.audio_secs)}</div><div class="cap">Minutes consumed</div></div>
      <div class="stat"><div class="num">${t.words.toLocaleString()}</div><div class="cap">Words dictated</div></div>
      <div class="stat"><div class="num">${fmtTimeSaved(t.words)}</div><div class="cap">Time saved @ 40 WPM</div></div>
      <div class="stat"><div class="num">${calcWpm(t.words, t.audio_secs) || "—"}</div><div class="cap">Your pace (WPM)</div></div>
      <div class="stat"><div class="num">${t.dictations.toLocaleString()}</div><div class="cap">Dictations</div></div>
      ${extra}
    </div>`;
}

function weekChart(days: number): string {
  const usage = state.usage;
  const keys = dayKeys(days).reverse();
  const vals = keys.map((k) => usage?.by_day[k]?.audio_secs ?? 0);
  const words = keys.map((k) => usage?.by_day[k]?.words ?? 0);
  const max = Math.max(1, ...vals);
  const cols = keys
    .map((k, i) => {
      const label = new Date(k + "T12:00:00").toLocaleDateString(undefined, { weekday: "short" });
      const h = Math.round((vals[i] / max) * 100);
      const tip = `${label}: ${fmtConsumed(vals[i])}, ${words[i].toLocaleString()} words`;
      return `<div class="bar-col" title="${esc(tip)}">
        <div class="bar-count">${words[i] ? words[i].toLocaleString() : ""}</div>
        <div class="bar-track"><div class="bar-fill" style="height:${vals[i] > 0 ? Math.max(h, 8) : 0}%"></div></div>
        <div class="bar-day">${days > 7 ? k.slice(8) : label}</div>
      </div>`;
    })
    .join("");
  return `<div class="chart${days > 7 ? " chart-wide" : ""}">${cols}</div>`;
}

function heatmapHtml(): string {
  const usage = state.usage;
  const weeks = 16;
  const today = noon(new Date());
  const start = shiftDays(today, -(today.getDay() + (weeks - 1) * 7));
  const cells: string[] = [];
  const { current } = streakInfo(usage);
  const streakDays = new Set(dayKeys(current));
  for (let i = 0; i < weeks * 7; i++) {
    const d = shiftDays(start, i);
    const key = ymd(d);
    const future = d > today;
    const words = future ? 0 : usage?.by_day[key]?.words ?? 0;
    const lvl = future ? -1 : heatLevel(words);
    const glow = !future && current > 1 && streakDays.has(key);
    const title = future ? "" : `${key}: ${words} words`;
    cells.push(
      `<span class="heat-cell${lvl >= 0 ? ` b${lvl}` : " future"}${glow ? " streak" : ""}" title="${esc(title)}"></span>`
    );
  }
  return `<div class="heat" style="grid-template-rows:repeat(7,12px)">${cells.join("")}</div>
    <div class="heat-legend">
      <span>Less</span>
      <span class="heat-cell b0"></span><span class="heat-cell b1"></span>
      <span class="heat-cell b2"></span><span class="heat-cell b3"></span>
      <span class="heat-cell b4"></span>
      <span>More</span>
    </div>`;
}

export function render(): string {
  const history = state.history;
  const t = periodTotals(state.usage, state.statsPeriod);
  const perModel = new Map<string, number>();
  history.forEach((h) => {
    const key = h.model || "unknown";
    perModel.set(key, (perModel.get(key) ?? 0) + 1);
  });
  const rows = [...perModel.entries()]
    .map(([id, n]) => {
      const used = historyModelLabel(id);
      return `<div class="dict-row"><div class="dict-rule">${esc(used.name || "unknown")}</div><b>${n}</b></div>`;
    })
    .join("");
  const { current, longest } = streakInfo(state.usage);
  const chips: [StatsPeriod, string][] = [
    ["today", "Today"],
    ["7d", "7 days"],
    ["30d", "30 days"],
    ["all", "All time"],
  ];
  const chartDays = state.statsPeriod === "30d" || state.statsPeriod === "all" ? 30 : 7;
  return `
    <h1>Insights</h1>
    <p class="page-sub">Minutes, pace, and time saved. Lifetime numbers survive Clear all.</p>
    <div class="filter-tabs" id="stats-period">
      ${chips.map(([id, l]) => `<button class="${state.statsPeriod === id ? "active" : ""}" data-period="${id}">${l}</button>`).join("")}
    </div>
    ${heroTiles(t)}
    <div class="card">
      <h3>${chartDays === 30 ? "Last 30 days" : "Last 7 days"}</h3>
      <p class="week-sub">Bar height is minutes spoken; numbers on top are words.</p>
      ${weekChart(chartDays)}
    </div>
    <div class="card">
      <h3>Activity</h3>
      <p class="week-sub">Current streak ${current} day${current === 1 ? "" : "s"} · longest ${longest}.</p>
      ${heatmapHtml()}
    </div>
    <div class="card"><h3>Dictations per model</h3>
      <p class="week-sub">From History (last ${history.length} saved takes), not the lifetime ledger.</p>
      ${rows || `<div class="empty">No data yet.</div>`}
    </div>`;
}

export function bind(): void {
  document.querySelectorAll("[data-period]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => {
      state.statsPeriod = (b as HTMLButtonElement).dataset.period as StatsPeriod;
      rerenderView();
    }
  );
}
