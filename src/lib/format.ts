import type { DayBucket, StatsPeriod, UsageStats } from "../types";

export const EMPTY_DAY: DayBucket = { dictations: 0, words: 0, audio_secs: 0, raw_words: 0, dict_hits: 0 };

export function esc(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

export function fmtDate(ts: number): string {
  if (!ts) return "imported";
  return new Date(ts * 1000).toLocaleString();
}

export function fmtDur(sec: number): string {
  if (!sec) return "—";
  return sec < 60 ? `${sec.toFixed(1)}s` : `${(sec / 60).toFixed(1)}m`;
}

export function wordCount(t: string): number {
  return t.split(/\s+/).filter(Boolean).length;
}

export function ymd(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export function noon(d: Date): Date {
  const x = new Date(d);
  x.setHours(12, 0, 0, 0);
  return x;
}

export function shiftDays(d: Date, n: number): Date {
  const x = noon(d);
  x.setDate(x.getDate() + n);
  return x;
}

export function dayKeys(count: number): string[] {
  const keys: string[] = [];
  let d = noon(new Date());
  for (let i = 0; i < count; i++) {
    keys.push(ymd(d));
    d = shiftDays(d, -1);
  }
  return keys;
}

export function fmtClock(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${m}:${r.toString().padStart(2, "0")}`;
}

export function fmtCompact(n: number): string {
  if (n >= 1_000_000) {
    const v = n / 1_000_000;
    return `${v >= 10 ? Math.round(v) : v.toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (n >= 1000) {
    const v = n / 1000;
    return `${v >= 10 ? Math.round(v) : v.toFixed(1).replace(/\.0$/, "")}K`;
  }
  return n.toLocaleString();
}

export function fmtClockTime(ts: number): string {
  if (!ts) return "";
  return new Date(ts * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }).toLowerCase();
}

export function dayHeading(ts: number): string {
  if (!ts) return "IMPORTED";
  const d = noon(new Date(ts * 1000));
  const today = noon(new Date());
  if (ymd(d) === ymd(today)) return "TODAY";
  if (ymd(d) === ymd(shiftDays(today, -1))) return "YESTERDAY";
  return d.toLocaleDateString(undefined, { weekday: "long", month: "short", day: "numeric" }).toUpperCase();
}

export function fmtConsumed(secs: number): string {
  if (!secs) return "0 min";
  if (secs < 60) return `${Math.round(secs)}s`;
  if (secs < 3600) {
    const m = secs / 60;
    return m >= 10 ? `${Math.round(m)} min` : `${m.toFixed(1)} min`;
  }
  const h = Math.floor(secs / 3600);
  const min = Math.round((secs % 3600) / 60);
  return min ? `${h}h ${min}m` : `${h}h`;
}

export function fmtTimeSaved(words: number): string {
  const min = words / 40;
  if (!words) return "0 min";
  if (min < 1) return `${Math.round(min * 60)}s`;
  if (min < 60) return min < 10 ? `${min.toFixed(1)} min` : `${Math.round(min)} min`;
  const h = Math.floor(min / 60);
  const m = Math.round(min % 60);
  return m ? `${h}h ${m}m` : `${h}h`;
}

export function calcWpm(words: number, secs: number): number {
  if (secs < 1 || words <= 0) return 0;
  return Math.round(words / (secs / 60));
}

export function greeting(): string {
  return "Welcome back";
}

export function periodTotals(usage: UsageStats | null, period: StatsPeriod): DayBucket {
  if (!usage) return { ...EMPTY_DAY };
  if (period === "all") {
    return {
      dictations: usage.lifetime_dictations,
      words: usage.lifetime_words,
      audio_secs: usage.lifetime_audio_secs,
      raw_words: usage.lifetime_raw_words,
      dict_hits: usage.lifetime_dict_hits,
    };
  }
  const n = period === "today" ? 1 : period === "7d" ? 7 : 30;
  const tot: DayBucket = { ...EMPTY_DAY };
  for (const k of dayKeys(n)) {
    const b = usage.by_day[k];
    if (!b) continue;
    tot.dictations += b.dictations;
    tot.words += b.words;
    tot.audio_secs += b.audio_secs;
    tot.raw_words += b.raw_words;
    tot.dict_hits += b.dict_hits;
  }
  return tot;
}

export function streakInfo(usage: UsageStats | null): { current: number; longest: number } {
  if (!usage) return { current: 0, longest: 0 };
  const keys = Object.keys(usage.by_day).sort();
  let longest = 0;
  let run = 0;
  let prev: string | null = null;
  for (const k of keys) {
    if ((usage.by_day[k]?.words ?? 0) <= 0) continue;
    if (prev) {
      const [y, m, d] = prev.split("-").map(Number);
      const next = shiftDays(new Date(y, m - 1, d), 1);
      run = ymd(next) === k ? run + 1 : 1;
    } else {
      run = 1;
    }
    prev = k;
    if (run > longest) longest = run;
  }
  let current = 0;
  let cursor = noon(new Date());
  while ((usage.by_day[ymd(cursor)]?.words ?? 0) > 0) {
    current += 1;
    cursor = shiftDays(cursor, -1);
  }
  return { current, longest };
}

export function heatLevel(words: number): number {
  if (words <= 0) return 0;
  if (words < 250) return 1;
  if (words < 500) return 2;
  if (words < 750) return 3;
  return 4;
}
