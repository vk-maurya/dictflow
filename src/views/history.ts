import { refreshPlayLabels } from "../lib/actions";
import { historyFiltered, historyModelLabel } from "../lib/derive";
import { esc, fmtDate, fmtDur, wordCount } from "../lib/format";
import { hooks, rerenderView } from "../lib/hooks";
import { ico } from "../lib/icons";
import { api } from "../lib/ipc";
import { refreshHistory } from "../lib/loaders";
import { state } from "../lib/store";
import { toast } from "../lib/toast";

export function render(): string {
  return `
    <h1>History</h1>
    <p class="page-sub">${state.history.length} dictation${state.history.length === 1 ? "" : "s"} stored on this device only.</p>
    <div class="card"><div class="row">
      <input type="text" id="hist-q" placeholder="Search transcripts…" value="${esc(state.historyQuery)}" style="flex:1;min-width:200px">
      <button class="danger-ghost small" id="hist-clear">Clear all</button>
    </div></div>
    <div id="hist-list"></div>`;
}

export function renderHistoryList(): void {
  const box = document.getElementById("hist-list");
  if (!box) return;
  const history = state.history;
  const items = historyFiltered();
  if (!items.length) {
    box.innerHTML = `<div class="empty">Nothing here yet — dictate something first.</div>`;
    return;
  }
  box.innerHTML = items
    .map((h) => {
      const idx = history.indexOf(h);
      const used = historyModelLabel(h.model);
      return `<div class="hist-item">
        <div class="hist-text">${esc(h.text)}</div>
        <div class="hist-meta">
          <span>${fmtDate(h.date_unix)}</span>
          ${h.model ? `<span class="badge ${used.engine}">${esc(used.name)}</span>` : ""}
          ${h.duration_secs ? `<span>${fmtDur(h.duration_secs)}</span>` : ""}
          <span>${wordCount(h.text)} words</span>
          <span class="spacer"></span>
          ${h.audio_path ? `<button class="icon-btn" data-play="${esc(h.audio_path)}">${ico("play")} Play</button>` : ""}
          <button class="icon-btn" data-copy-hist="${idx}">Copy</button>
          <button class="icon-btn" data-correct-hist="${idx}">Correct</button>
          <button class="icon-btn" data-del-hist="${idx}">Delete</button>
        </div>
        ${state.correctingIdx === idx ? `<div class="correct-form">
          <label class="field">Heard<input type="text" id="corr-heard" value="${esc(h.raw_text || h.text)}"></label>
          <label class="field">Should be<input type="text" id="corr-written" placeholder="the correct spelling or phrase"></label>
          <button class="small" id="corr-add">Add to dictionary</button>
        </div>` : ""}
      </div>`;
    })
    .join("");
  refreshPlayLabels();
}

export function bind(): void {
  const q = document.getElementById("hist-q") as HTMLInputElement | null;
  q?.addEventListener("input", () => {
    state.historyQuery = q.value;
    hooks.renderHistoryList();
  });
  (document.getElementById("hist-clear") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    await api.clearHistory();
    await refreshHistory();
    toast("History cleared — Insights totals kept", "success");
  });
  document.querySelectorAll("[data-del-hist]").forEach((b) =>
    (b as HTMLButtonElement).onclick = async () => {
      await api.deleteHistoryItem(Number((b as HTMLButtonElement).dataset.delHist));
      await refreshHistory();
    }
  );
  document.querySelectorAll("[data-correct-hist]").forEach((b) =>
    (b as HTMLButtonElement).onclick = () => {
      const idx = Number((b as HTMLButtonElement).dataset.correctHist);
      state.correctingIdx = state.correctingIdx === idx ? null : idx;
      rerenderView();
    }
  );
  (document.getElementById("corr-add") as HTMLButtonElement | null)?.addEventListener("click", async () => {
    const heard = (document.getElementById("corr-heard") as HTMLInputElement | null)?.value ?? "";
    const written = (document.getElementById("corr-written") as HTMLInputElement | null)?.value ?? "";
    const res = await api.addCorrection(heard, written);
    if (res) {
      state.dict = res;
      state.correctingIdx = null;
      toast("Added to dictionary", "success");
      rerenderView();
    }
  });
}
