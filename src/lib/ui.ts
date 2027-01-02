import { esc } from "./format";

export function permBadge(ok: boolean): string {
  return ok
    ? `<span class="perm-status ok">Granted</span>`
    : `<span class="perm-status need">Needed</span>`;
}

export function permRow(kind: string, title: string, desc: string, ok: boolean): string {
  const action = ok ? "" : `<button class="small" data-perm="${kind}">Enable</button>`;
  return `<div class="set-row">
    <div><b>${title}</b> ${permBadge(ok)}<div class="desc">${desc}</div></div>
    ${action}
  </div>`;
}

export function meter(label: string, value: number): string {
  return `<div class="meter"><span class="lbl">${label}</span><div class="bar"><div style="width:${Math.round(value * 10)}%"></div></div><span>${value.toFixed(1)}</span></div>`;
}

/** Progress bar + file label markup, shared by the model cards and onboarding. */
export function progressHtml(id: string, file: string, pct: number | null, fileId = true): string {
  return `<div class="progress"><div id="dlbar-${id}" style="width:${pct ?? 0}%"></div></div>
    <div class="dl-file"${fileId ? ` id="dlfile-${id}"` : ""}>${esc(file)}${pct != null ? ` — ${pct}%` : ""}</div>`;
}
